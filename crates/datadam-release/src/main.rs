//! Makes the files of a release, in the same way on a developer's Mac and in
//! `.github/workflows/release.yml`. See "Releasing" in CONTRIBUTING.md.

mod bundle;
mod changes;
mod key;
mod licenses;
mod notes;
mod prepare;
mod sign;
#[cfg(test)]
mod testing;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context as _, Result, bail, ensure};
use datadam_core::domain::update::Version;
use datadam_infra::envelope;

const USAGE: &str = "\
Usage: datadam-release <command>

  keygen --out <dir>                          make the key that signs releases
  prepare --version <version>                 put the files in changes/ in CHANGELOG.md, and
                                              set the version. Commits nothing
  check --tag <tag>                           is this checkout ready to be released as <tag>?
  bundle --binary <path> --out <dir> [--test] make Datadam.app and its zip
  sign --dist <dir>                           sign the zip in <dir> with $DATADAM_UPDATE_KEY

--test allows a binary that uses a test address or a test key for updates.";

/// The only system there are releases for.
const PLATFORM: &str = "macos-arm64";

fn zip_name(version: Version) -> String {
    format!("Datadam-{version}-{PLATFORM}.zip")
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<()> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let version: Version = env!("CARGO_PKG_VERSION").parse()?;
    match args[..] {
        ["keygen", "--out", dir] => {
            let (path, public) = key::generate(Path::new(dir))?;
            println!("Private key: {}", path.display());
            println!("Public key, for crates/datadam-infra/update-key.pub:");
            println!("{public}");
        }
        ["prepare", "--version", next] => {
            prepare::prepare(&root(), next.parse()?)?;
            println!("Prepared {next}: look at it with `git diff`, and commit it");
        }
        ["check", "--tag", tag] => {
            let left = changes::files(&root().join(changes::FOLDER))?;
            let left: Vec<String> = left.iter().map(|file| changes::shown(file)).collect();
            check(tag, version, &changelog()?, &envelope::public_keys(), &left)?;
            println!("Ready to release {version}");
        }
        ["bundle", "--binary", binary, "--out", out] => {
            make_bundle(binary, out, version, false)?;
        }
        ["bundle", "--binary", binary, "--out", out, "--test"] => {
            make_bundle(binary, out, version, true)?;
        }
        ["sign", "--dist", dist] => {
            let secret = std::env::var(key::ENV)
                .ok()
                .filter(|secret| !secret.trim().is_empty())
                .with_context(|| format!("{} is not set", key::ENV))?;
            let key = key::parse(&secret)?;
            let notes = notes::section(&changelog()?, version)?;
            let dist = Path::new(dist);
            sign::sign(dist, version, &notes, &key, &envelope::public_keys())?;
            println!("Signed {}", dist.join(zip_name(version)).display());
        }
        _ => bail!("Unknown command or options\n\n{USAGE}"),
    }
    Ok(())
}

/// Whether the source is ready to be released under `tag`.
fn check(
    tag: &str,
    version: Version,
    changelog: &str,
    keys: &[Vec<u8>],
    left: &[String],
) -> Result<()> {
    ensure!(
        tag == format!("v{version}"),
        "The tag is {tag:?}, but this is version {version}, which needs the tag \"v{version}\""
    );
    notes::section(changelog, version)?;
    ensure!(
        left.is_empty(),
        "These changes are not in the notes of {version}: {}. Add their points to \
         its section in CHANGELOG.md by hand, and remove these files",
        left.join(", ")
    );
    ensure!(
        !keys.is_empty(),
        "There is no public key in crates/datadam-infra/update-key.pub, so this Datadam could \
         never update"
    );
    Ok(())
}

fn make_bundle(binary: &str, out: &str, version: Version, test: bool) -> Result<()> {
    let icon = root().join("assets/logo/datadam.icns");
    let licenses = licenses::file(&root())?;
    let (binary, out) = (Path::new(binary), Path::new(out));
    let zip = bundle::bundle(binary, &icon, &licenses, out, version, test)?;
    println!("Made {}", zip.display());
    Ok(())
}

fn changelog() -> Result<String> {
    let path = root().join("CHANGELOG.md");
    std::fs::read_to_string(&path).with_context(|| format!("Reading {} failed", path.display()))
}

/// The checkout this tool was built from.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANGELOG: &str = "## 0.2.0\n- New\n";

    fn problem(tag: &str, version: &str, keys: &[Vec<u8>]) -> String {
        check(tag, version.parse().unwrap(), CHANGELOG, keys, &[])
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn a_release_needs_the_right_tag_notes_and_a_public_key() {
        let keys = [vec![1; 32]];
        check("v0.2.0", "0.2.0".parse().unwrap(), CHANGELOG, &keys, &[]).unwrap();
        for tag in ["0.2.0", "v0.2.1", "v0.2.0-beta", ""] {
            assert!(problem(tag, "0.2.0", &keys).contains("needs the tag \"v0.2.0\""));
        }
        assert!(problem("v0.3.0", "0.3.0", &keys).contains("no section \"## 0.3.0\""));
        assert!(problem("v0.2.0", "0.2.0", &[]).contains("no public key"));
    }

    #[test]
    fn a_change_that_is_not_in_the_notes_stops_a_release() {
        let left = ["changes/33.md".into(), "changes/34.md".into()];
        let version = "0.2.0".parse().unwrap();
        let problem = check("v0.2.0", version, CHANGELOG, &[vec![1; 32]], &left).unwrap_err();
        let problem = problem.to_string();
        assert!(
            problem.contains("changes/33.md, changes/34.md"),
            "{problem}"
        );
        // `prepare` refuses a version that is there already.
        assert!(!problem.contains("prepare"), "{problem}");
        assert!(problem.contains("CHANGELOG.md by hand"), "{problem}");
    }
}
