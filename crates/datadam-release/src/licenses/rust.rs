//! The licenses of Rust's standard library, which is in every Rust program.
//! Rust itself comes with a page about them. That page also has the crates
//! that are only for tests or other systems, and it can miss one. So the
//! libraries that are there to link with decide what is in the app.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, ensure};

use super::crates::{TARGET, names, output};
use super::{Part, Text};

/// Where the page and the texts are, in the folder of Rust.
const DOC: &str = "share/doc/rust";

pub(super) fn parts(root: &Path) -> Result<Vec<Part>> {
    let rustc = |args: &[&str]| {
        let program = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        output(Command::new(program).args(args).current_dir(root))
    };
    let about = rustc(&["-vV"])?;
    let release = about
        .lines()
        .find_map(|line| line.strip_prefix("release: "))
        .context("rustc did not tell its version")?;
    let doc = PathBuf::from(rustc(&["--print", "sysroot"])?.trim()).join(DOC);
    let libraries = rustc(&["--print", "target-libdir", "--target", TARGET])?;
    let libraries = names(Path::new(libraries.trim()))?;
    let page = |name: &str| {
        let page = doc.join(name);
        let page = std::fs::read_to_string(&page)
            .with_context(|| format!("Reading {} failed", page.display()))?;
        read_page(&page)
    };
    let (own, others) = page("COPYRIGHT-library.html")?;
    // The page about all of Rust, with the compiler.
    let others = linked(&libraries, others, || Ok(page("COPYRIGHT.html")?.1))?;
    let mut texts = vec![Text::new(&own)];
    for id in licenses(&own) {
        texts.push(Text::read(&doc.join(format!("licenses/{id}.txt")))?);
    }
    let mut parts = vec![Part {
        name: format!("Rust standard library {release}"),
        license: "Apache-2.0 OR MIT".into(),
        about: vec!["Source: https://github.com/rust-lang/rust".into()],
        texts,
    }];
    parts.extend(others.into_iter().map(|other| Part {
        name: format!(
            "{} {} (in Rust's standard library)",
            other.name, other.version
        ),
        about: vec![format!(
            "Source: https://crates.io/crates/{}/{}",
            other.name, other.version
        )],
        license: other.license,
        texts: other.texts,
    }));
    Ok(parts)
}

/// The libraries that are Rust's own code. The files of these are on the page.
const OWN: [&str; 15] = [
    "alloc",
    "compiler_builtins",
    "core",
    "panic_abort",
    "panic_unwind",
    "proc_macro",
    "profiler_builtins",
    "rustc_std_workspace_alloc",
    "rustc_std_workspace_core",
    "rustc_std_workspace_std",
    "std",
    "std_detect",
    "sysroot",
    "test",
    "unwind",
];

/// The crates of others in `files`, the libraries to link with. `page` has
/// them, or else `more`, which takes longer. One that neither has is an error:
/// otherwise nobody would see that its license is missing.
fn linked(
    files: &[String],
    page: Vec<Other>,
    more: impl FnOnce() -> Result<Vec<Other>>,
) -> Result<Vec<Other>> {
    let mut wanted: BTreeSet<String> = files.iter().filter_map(|file| library(file)).collect();
    ensure!(
        wanted.contains("std"),
        "The standard library of Rust for {TARGET} is not installed"
    );
    wanted.retain(|name| !OWN.contains(&&**name));
    // A part of `compiler_builtins`, with a license of its own.
    wanted.insert("libm".into());
    let crate_name = |other: &Other| other.name.replace('-', "_");
    let missing = |found: &[Other]| {
        let mut missing = wanted.clone();
        missing.retain(|name| !found.iter().any(|other| crate_name(other) == *name));
        missing
    };
    let mut found = page;
    found.retain(|other| wanted.contains(&crate_name(other)));
    let left = missing(&found);
    if !left.is_empty() {
        let more = more()?.into_iter();
        found.extend(more.filter(|other| left.contains(&crate_name(other))));
    }
    let left = Vec::from_iter(missing(&found));
    ensure!(
        left.is_empty(),
        "Rust links {} into the app, and has no license for it on its pages. Is it Rust's own \
         code? Then add it to OWN in licenses/rust.rs of datadam-release. Otherwise add its \
         license there",
        left.join(", ")
    );
    Ok(found)
}

/// `cfg_if`, for `libcfg_if-1c79bfb7a853ce95.rlib`.
fn library(file: &str) -> Option<String> {
    let name = file.strip_prefix("lib")?.strip_suffix(".rlib")?;
    Some(name.rsplit_once('-')?.0.to_owned())
}

/// A crate that the standard library is made with.
struct Other {
    name: String,
    version: String,
    license: String,
    texts: Vec<Text>,
}

/// What the page says about the files of the library itself, and the crates
/// that it is made with.
fn read_page(page: &str) -> Result<(String, Vec<Other>)> {
    const CHANGED: &str = "The page of Rust about licenses has another form than expected";
    let (_, page) = page
        .split_once("<h2 id=\"longer-version\">")
        .and_then(|(_, rest)| rest.split_once("</h2>"))
        .context(CHANGED)?;
    let (own, others) = page
        .split_once("<h2 id=\"out-of-tree-dependencies\">")
        .context(CHANGED)?;
    let own = own_files(own);
    let others: Option<Vec<Other>> = others.split("<h3>").skip(1).map(other).collect();
    let others = others.context(CHANGED)?;
    ensure!(
        own.contains("License: ") && others.iter().any(|other| !other.texts.is_empty()),
        CHANGED
    );
    Ok((own, others))
}

/// The lines of the page, with an empty one between the files.
fn own_files(html: &str) -> String {
    let mut out = String::new();
    for line in plain(html).lines().map(str::trim) {
        // Only says that more files follow.
        if line.is_empty() || line == "Exceptions:" {
            continue;
        }
        if !line.starts_with("License:") && !line.starts_with("Copyright:") && !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn other(html: &str) -> Option<Other> {
    let title = plain(html.split_once("</h3>")?.0);
    let title = title.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
    let dash = title
        .match_indices('-')
        .map(|(at, _)| at)
        .find(|at| title[at + 1..].starts_with(|c: char| c.is_ascii_digit()))?;
    let license = html.split_once("<b>License:</b>")?.1.split_once("</p>")?.0;
    let texts = html.split("<pre>").skip(1);
    Some(Other {
        name: title[..dash].to_owned(),
        version: title[dash + 1..].trim().to_owned(),
        license: plain(license).trim().to_owned(),
        texts: texts
            .map(|text| Some(Text::new(&plain(text.split_once("</pre>")?.0))))
            .collect::<Option<_>>()?,
    })
}

/// The names of the licenses in `own`, such as `MIT`.
fn licenses(own: &str) -> BTreeSet<&str> {
    own.lines()
        .filter_map(|line| line.strip_prefix("License: "))
        .flat_map(|line| line.split([' ', '(', ')']))
        .filter(|word| !matches!(*word, "" | "AND" | "OR" | "WITH"))
        .collect()
}

/// The text of a piece of a page.
fn plain(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(at) = rest.find(['<', '&']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = if rest.starts_with('<') { '>' } else { ';' };
        let Some(close) = rest.find(end) else { break };
        out.extend(character(&rest[1..close]).filter(|_| end == ';'));
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out
}

/// What `#34` in `&#34;` stands for.
fn character(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "nbsp" => Some(' '),
        _ => {
            let number = name.strip_prefix('#')?;
            let number = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(number)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r##"<h1>Copyright</h1>
<h2 id="short-version">Short</h2> Short.
<h2 id="longer-version">Longer version</h2>
<p>Copyrights are kept by <a href="https://example.test">their makers</a>.</p>
<h2 id="in-tree-files">In-tree files</h2>
<div style="x"><p>
  <b>File/Directory:</b> <code>.</code>
  </p>
  <p><b>License:</b> Apache-2.0 OR MIT</p>
  <p><b>Copyright:</b> The Rust Project</p>
  <p><b>Exceptions:</b></p>
  <div><p><b>File/Directory:</b> <code>core/unicode</code></p>
  <p><b>License:</b> Unicode-3.0</p></div>
</div>
<h2 id="out-of-tree-dependencies">Out-of-tree dependencies</h2>
<p>These.</p>
    <h3>📦 cfg-if-1.0.4</h3>
    <p><b>License:</b> MIT OR Apache-2.0</p>
    <summary><code>LICENSE-MIT</code></summary><pre>
Copyright &#60;a@example.test&#62; &#34;A&#34; &amp; B
</pre>
"##;

    #[test]
    fn the_page_of_rust_gives_its_own_files_and_the_crates() {
        let (own, others) = read_page(PAGE).unwrap();
        assert_eq!(
            own,
            "Copyrights are kept by their makers.\n\n\
             In-tree files\n\n\
             File/Directory: .\nLicense: Apache-2.0 OR MIT\nCopyright: The Rust Project\n\n\
             File/Directory: core/unicode\nLicense: Unicode-3.0\n"
        );
        assert_eq!(
            licenses(&own).into_iter().collect::<Vec<_>>(),
            ["Apache-2.0", "MIT", "Unicode-3.0"]
        );
        let [other] = &others[..] else {
            panic!("one crate")
        };
        assert_eq!(
            (&*other.name, &*other.version, &*other.license),
            ("cfg-if", "1.0.4", "MIT OR Apache-2.0")
        );
        assert_eq!(
            other.texts,
            [Text("Copyright <a@example.test> \"A\" & B".into())]
        );
    }

    #[test]
    fn a_page_with_another_form_is_an_error() {
        assert!(read_page("<h1>Copyright</h1>").is_err());
        assert!(read_page(&PAGE.replace("pre>", "div>")).is_err());
    }

    fn others(names: &[&str]) -> Vec<Other> {
        let other = |name: &&str| Other {
            name: (*name).into(),
            version: "1.0.0".into(),
            license: "MIT".into(),
            texts: vec![Text::new("MIT")],
        };
        names.iter().map(other).collect()
    }

    #[test]
    fn each_library_that_is_linked_has_a_license() {
        let files = ["libstd-1a.rlib", "libcore-1a.rlib", "libcfg_if-1a.rlib"];
        let mut files: Vec<String> = files.map(String::from).to_vec();
        let page = || others(&["cfg-if", "libm", "only-for-tests"]);
        let names = |found: Vec<Other>| Vec::from_iter(found.into_iter().map(|other| other.name));

        let found = linked(&files, page(), || panic!("all are on the first page"));
        assert_eq!(names(found.unwrap()), ["cfg-if", "libm"]);

        files.push("libaddr2line-1a.rlib".into());
        let found = linked(&files, page(), || Ok(others(&["addr2line", "cfg-if"])));
        assert_eq!(names(found.unwrap()), ["cfg-if", "libm", "addr2line"]);

        let error = linked(&files, page(), || Ok(others(&["cfg-if"]))).err();
        let error = error.unwrap().to_string();
        assert!(error.starts_with("Rust links addr2line into"), "{error}");
        assert!(linked(&[], page(), || Ok(Vec::new())).is_err());
    }

    #[test]
    fn a_library_is_known_by_the_name_of_its_file() {
        let name = |file| library(file);
        assert_eq!(name("libcfg_if-1c79bfb7.rlib").as_deref(), Some("cfg_if"));
        assert_eq!(name("libcfg_if-1c79bfb7.rmeta"), None);
    }
}
