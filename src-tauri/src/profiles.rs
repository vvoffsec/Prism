use crate::{err, git, state::*, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};
#[derive(Clone, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub route: Route,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct TestResult {
    pub version: u32,
    pub at: u64,
    pub failure: Option<String>,
}

const TEST_VERSION: u32 = 2;
impl Db {
    pub fn qualified(&self, route: &Route) -> bool {
        route.local
            && route.fingerprint.as_ref().is_some_and(|key| {
                self.testing.as_ref() != Some(key)
                    && self
                        .local_tests
                        .get(key)
                        .is_some_and(|t| t.version == TEST_VERSION && t.failure.is_none())
            })
    }
    pub fn record_test(&mut self, key: String, failure: Option<String>) {
        self.local_tests.insert(
            key,
            TestResult {
                version: TEST_VERSION,
                at: now(),
                failure,
            },
        );
        self.suggestions.clear();
    }
}
fn digest(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut File::open(path).map_err(err)?, &mut hash).map_err(err)?;
    Ok(format!("{:x}", hash.finalize()))
}
pub fn inspect(route: &Route) -> Result<String> {
    let engine = route.engine.as_ref().ok_or("Select an engine.")?;
    let weights = route.weights.as_ref().ok_or("Select a model.")?;
    let mut magic = [0; 4];
    File::open(weights)
        .and_then(|mut f| f.read_exact(&mut magic))
        .map_err(err)?;
    if &magic != b"GGUF" {
        return Err("Expected a GGUF file.".into());
    }
    Ok(format!("{}:{}", digest(engine)?, digest(weights)?))
}
impl Db {
    pub fn selected(&self) -> Route {
        self.profiles
            .iter()
            .find(|p| {
                Some(&p.name) == self.selected_profile.as_ref()
                    && p.route.engine == self.engine
                    && p.route.weights == self.weights
            })
            .map(|p| p.route.clone())
            .unwrap_or(Route {
                local: true,
                model: "prism-gguf".into(),
                engine: self.engine.clone(),
                weights: self.weights.clone(),
                ..Default::default()
            })
    }
    pub fn select_profile(&mut self, name: String) -> Result<()> {
        let p = self
            .profiles
            .iter()
            .find(|p| p.name == name)
            .ok_or("Unknown profile.")?;
        self.engine = p.route.engine.clone();
        self.weights = p.route.weights.clone();
        self.selected_profile = Some(name);
        self.suggestions.clear();
        Ok(())
    }
}
pub fn download(dir: &Path, backend: &str) -> Result<PathBuf> {
    if !cfg!(target_arch = "x86_64") {
        return Err("Choose a compatible installed engine on this architecture.".into());
    }
    let expected = match backend {
        "cpu" => "569042e4175c4c478a426aed1d6493c658fe41ae4217b60791125d998faa8e88",
        "vulkan" => "7850b6925a12084c97f459ef95c710d979319f3fa1975d5f10f797418b9eb87a",
        "sycl" => "729fad937022b99b31d3f519e8308261e7fcfeefe18296516c0d488e71b3de0a",
        _ => return Err("Unsupported engine.".into()),
    };
    let sys = PathBuf::from(std::env::var_os("SystemRoot").ok_or("Missing Windows directory.")?)
        .join("System32");
    let tmp = tempfile::tempdir_in(dir).map_err(err)?;
    let archive = tmp.path().join("runtime.zip");
    let url=format!("https://github.com/ggml-org/llama.cpp/releases/download/b13810/llama-b13810-bin-win-{backend}-x64.zip");
    if !git::hidden(sys.join("curl.exe"))
        .current_dir(tmp.path())
        .args([
            "-q",
            "-fsSL",
            "--proto",
            "=https",
            "--max-time",
            "900",
            "--max-filesize",
            "200000000",
            "-o",
            "runtime.zip",
            &url,
        ])
        .status()
        .map_err(err)?
        .success()
        || digest(&archive)? != expected
    {
        return Err("Engine download or verification failed. Existing profile unchanged.".into());
    }
    // Only the pinned release bytes can reach the system extractor.
    if !git::hidden(sys.join("tar.exe"))
        .current_dir(tmp.path())
        .args(["-xf", "runtime.zip"])
        .status()
        .map_err(err)?
        .success()
    {
        return Err("Could not extract engine.".into());
    }
    fs::remove_file(archive).map_err(err)?;
    let file = tmp.path().join("llama-server.exe");
    if !file.is_file()
        || !git::hidden(&file)
            .current_dir(tmp.path())
            .arg("--version")
            .output()
            .map_err(err)?
            .status
            .success()
    {
        return Err("Engine incompatible. Choose a different build.".into());
    }
    let home = dir.join(format!("llama-{backend}-{}", id()));
    fs::rename(tmp.path(), &home).map_err(err)?;
    Ok(home.join("llama-server.exe"))
}
#[test]
#[ignore = "Downloads official Windows llama.cpp builds"]
fn install_engines() {
    let tmp = tempfile::tempdir().unwrap();
    for backend in ["cpu", "vulkan", "sycl"] {
        println!("{backend}");
        assert!(download(tmp.path(), backend).unwrap().is_file())
    }
}
