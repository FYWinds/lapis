//! Collects the licenses of all third-party code compiled into the client.

#[path = "src/projects.rs"]
mod projects;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

use projects::{Licenses, Part, Project};
use serde::Deserialize;

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    resolve: Resolve,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    name: String,
    /// `None` for the crates of this workspace.
    source: Option<String>,
    license: Option<String>,
    license_file: Option<PathBuf>,
    repository: Option<String>,
    manifest_path: PathBuf,
}

#[derive(Deserialize)]
struct Resolve {
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
struct Node {
    id: String,
    deps: Vec<Dependency>,
}

#[derive(Deserialize)]
struct Dependency {
    pkg: String,
    dep_kinds: Vec<Kind>,
}

#[derive(Deserialize)]
struct Kind {
    /// `None` for normal dependencies, as opposed to those of tests and build
    /// scripts.
    kind: Option<String>,
}

fn main() {
    let here = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let crates = here.parent().expect("the crate is in a workspace");
    let workspace = crates.parent().expect("the crate is in a workspace");
    let icons = crates.join("lapis-ui/assets/LICENSE-lucide");
    let dictionary = crates.join("lapis-find/data/LICENSE-JMdict");
    for path in [
        workspace.join("Cargo.toml"),
        workspace.join("Cargo.lock"),
        icons.clone(),
        dictionary.clone(),
    ] {
        println!("cargo::rerun-if-changed={}", path.display());
    }
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=src/projects.rs");
    for entry in fs::read_dir(crates)
        .expect("the crates directory is readable")
        .flatten()
    {
        let manifest = entry.path().join("Cargo.toml");
        if manifest.is_file() {
            println!("cargo::rerun-if-changed={}", manifest.display());
        }
    }

    let mut shelf = Shelf::default();
    let icons = fs::read_to_string(icons).expect("the license of the icons is readable");
    shelf.put(
        Project {
            name: "Lucide".into(),
            part: Part::Icons,
            license: "ISC".into(),
            address: Some("https://lucide.dev".into()),
            texts: Vec::new(),
        },
        vec![icons],
    );
    let dictionary =
        fs::read_to_string(dictionary).expect("the license of the dictionary is readable");
    shelf.put(
        Project {
            name: "JMdict / KANJIDIC2 (EDRDG)".into(),
            part: Part::Dictionary,
            license: "CC-BY-SA-4.0".into(),
            address: Some("https://www.edrdg.org".into()),
            texts: Vec::new(),
        },
        vec![dictionary],
    );
    for package in compiled_in(metadata(workspace)) {
        shelf.put_package(package);
    }
    let licenses = shelf.licenses();

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("set by cargo"));
    let text = serde_json::to_vec(&licenses).expect("the licenses serialize");
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(&text, 9);
    fs::write(out.join("licenses.bin"), packed).expect("the output directory is writable");
    let count = licenses.projects.len().to_string();
    fs::write(out.join("count.rs"), count).expect("the output directory is writable");
}

fn metadata(workspace: &Path) -> Metadata {
    let ask = |offline: bool| {
        let mut cargo = Command::new(env::var_os("CARGO").expect("set by cargo"));
        cargo
            .current_dir(workspace)
            .args(["metadata", "--format-version", "1", "--filter-platform"])
            .arg(env::var_os("TARGET").expect("set by cargo"));
        if offline {
            cargo.arg("--offline");
        }
        cargo.output().expect("cargo can be started")
    };
    // Fails offline if packages that only tests need were not downloaded yet.
    let mut answer = ask(true);
    if !answer.status.success() {
        answer = ask(false);
    }
    assert!(
        answer.status.success(),
        "`cargo metadata` failed: {}",
        String::from_utf8_lossy(&answer.stderr)
    );
    serde_json::from_slice(&answer.stdout).expect("`cargo metadata` prints the requested format")
}

/// Returns the third-party packages that are compiled into the client.
fn compiled_in(metadata: Metadata) -> Vec<Package> {
    let nodes: HashMap<&str, &Node> = metadata
        .resolve
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let is_client = |package: &&Package| package.source.is_none() && package.name == "lapis";
    let client = metadata.packages.iter().find(is_client);
    let mut next = vec![client.expect("the client is in the workspace").id.as_str()];
    let mut found = HashSet::new();
    while let Some(id) = next.pop() {
        if !found.insert(id.to_owned()) {
            continue;
        }
        let deps = nodes[id].deps.iter();
        let deps = deps.filter(|dep| dep.dep_kinds.iter().any(|it| it.kind.is_none()));
        next.extend(deps.map(|dep| dep.pkg.as_str()));
    }
    let mut packages = metadata.packages;
    packages.retain(|package| package.source.is_some() && found.contains(&package.id));
    packages
}

#[derive(Default)]
struct Shelf {
    /// Keyed by lowercase name and license, so that several versions of a
    /// project with the same license are listed once.
    projects: BTreeMap<(String, String), Project>,
    texts: Vec<String>,
    places: HashMap<String, usize>,
}

impl Shelf {
    fn put(&mut self, mut project: Project, texts: Vec<String>) {
        for text in texts {
            // Line endings depend on the system on which it was packaged.
            let text = text.replace("\r\n", "\n");
            let text = text.trim_start_matches('\u{feff}').trim_matches('\n');
            let text = text.trim_end().to_owned();
            let next = self.texts.len();
            let at = *self.places.entry(text.clone()).or_insert(next);
            if at == next {
                self.texts.push(text);
            }
            if !project.texts.contains(&at) {
                project.texts.push(at);
            }
        }
        let key = (project.name.to_lowercase(), project.license.clone());
        let known = self.projects.entry(key).or_insert_with(|| Project {
            texts: Vec::new(),
            ..project.clone()
        });
        for at in project.texts {
            if !known.texts.contains(&at) {
                known.texts.push(at);
            }
        }
    }

    fn put_package(&mut self, package: Package) {
        /// `LICENSE-MIT-something` covers code copied from the project
        /// `something`.
        const TAKEN: &str = "LICENSE-MIT-";
        let dir = package
            .manifest_path
            .parent()
            .expect("a manifest is in a directory");
        let is_from_git = package
            .source
            .as_deref()
            .is_some_and(|it| it.starts_with("git+"));
        let mut files = license_files(dir);
        files.extend(package.license_file.map(|file| dir.join(file)));
        if files.is_empty() && is_from_git {
            // The workspace may have one license file for all of its crates.
            let above = dir.ancestors().skip(1).take(2);
            files = above
                .map(license_files)
                .find(|it| !it.is_empty())
                .unwrap_or_default();
        }
        files.sort();
        files.dedup();
        let mut texts = Vec::new();
        for file in files {
            let Some(text) = read(&file) else {
                continue;
            };
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            match name.strip_prefix(TAKEN) {
                Some(name) => self.put(
                    Project {
                        name: name.to_owned(),
                        part: Part::Code,
                        license: "MIT".into(),
                        address: None,
                        texts: Vec::new(),
                    },
                    vec![text],
                ),
                None => texts.push(text),
            }
        }
        // `MIT/Apache-2.0` is an older syntax for `MIT OR Apache-2.0`.
        let license = package.license.unwrap_or_default();
        let license = license.split('/').map(str::trim).collect::<Vec<_>>();
        self.put(
            Project {
                name: package.name,
                part: Part::Library,
                license: license.join(" OR "),
                address: package.repository,
                texts: Vec::new(),
            },
            texts,
        );
    }

    fn licenses(self) -> Licenses {
        Licenses {
            projects: self.projects.into_values().collect(),
            texts: self.texts,
        }
    }
}

fn license_files(dir: &Path) -> Vec<PathBuf> {
    const NAMES: [&str; 6] = [
        "license",
        "licence",
        "copying",
        "unlicense",
        "notice",
        "copyright",
    ];
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    let paths = entries.map(|entry| entry.path());
    let is_license = |path: &PathBuf| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let name = name.to_lowercase();
        path.is_file() && NAMES.iter().any(|it| name.starts_with(it))
    };
    paths.filter(is_license).collect()
}

fn read(file: &Path) -> Option<String> {
    let text = String::from_utf8_lossy(&fs::read(file).ok()?).into_owned();
    // On Windows, git checks out a symbolic link as a file with the target path.
    let is_link = text.len() < 200 && text.trim_start().starts_with("..");
    if is_link {
        let target = file.parent()?.join(text.trim());
        return fs::read_to_string(target).ok();
    }
    Some(text).filter(|text| !text.trim().is_empty())
}
