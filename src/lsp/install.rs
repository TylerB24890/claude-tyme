use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const TYPESCRIPT: &str = "7.0.2";
const ARM64_SHA512: &str = "828c336abf4cc12fda456a7a7f76b8294ab34630198ceb2618d08ce8b713817ba6f9d05f82c05530df8082f38209b82e5f289c93a2c986906ccf131e6c9f2cc8";
const X64_SHA512: &str = "499f716489ea02936534673db345b5552b24b5848e7bd705a8d388aa63751acf129a48ca65816dd35ec6e15c0fc404889ce0ee01d6d35bbb1788551ff3ddd180";

/// Fetches the TypeScript server on first use and returns its program. The download is a pinned version, checked against a pinned checksum before anything runs.
pub fn install(servers: &Path) -> Result<PathBuf, String> {
    let (arch, checksum) = match std::env::consts::ARCH {
        "aarch64" => ("arm64", ARM64_SHA512),
        _ => ("x64", X64_SHA512),
    };
    let home = servers.join(format!("typescript-{TYPESCRIPT}-{arch}"));
    let program = home.join("package/lib/tsc");
    if program.is_file() {
        return Ok(program);
    }
    fs::create_dir_all(servers).map_err(|err| err.to_string())?;
    let archive = servers.join(format!("typescript-{TYPESCRIPT}-{arch}.tgz"));
    let url = format!(
        "https://registry.npmjs.org/@typescript/typescript-darwin-{arch}/-/typescript-darwin-{arch}-{TYPESCRIPT}.tgz"
    );
    fetch(&url, &archive, checksum)?;
    unpack(&archive, &home)?;
    let _ = fs::remove_file(&archive);
    Ok(program)
}

fn fetch(url: &str, file: &Path, checksum: &str) -> Result<(), String> {
    let part = part(file);
    run(Command::new("/usr/bin/curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--output",
        ])
        .arg(&part)
        .arg(url))?;
    let sum = run(Command::new("/usr/bin/shasum")
        .args(["-a", "512"])
        .arg(&part))?;
    if sum.split_whitespace().next() != Some(checksum) {
        let _ = fs::remove_file(&part);
        return Err(format!("the download of {url} didn't match its checksum"));
    }
    fs::rename(&part, file).map_err(|err| err.to_string())
}

/// Unpacked beside the target and renamed into place, so a half-unpacked folder is never mistaken for an install.
fn unpack(archive: &Path, home: &Path) -> Result<(), String> {
    let part = part(home);
    let _ = fs::remove_dir_all(&part);
    fs::create_dir_all(&part).map_err(|err| err.to_string())?;
    run(Command::new("/usr/bin/tar")
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(&part))?;
    fs::rename(&part, home).map_err(|err| err.to_string())
}

fn part(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".part");
    name.into()
}

fn run(command: &mut Command) -> Result<String, String> {
    let output = command.output().map_err(|err| err.to_string())?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let errors = String::from_utf8_lossy(&output.stderr);
    Err(errors.lines().next().unwrap_or("failed").to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lsp::protocol::file_uri;
    use crate::test_support::fixture;

    const HELLO_SHA512: &str = "9b71d224bd62f3785d96d46ad3ea3d73319bfbc2890caadae2dff72519673ca72323c3d99ba5c11d7c7acc6e14b8c5da0c4663475c2e5c3adef46f73bcdec043";

    #[test]
    fn fetch_keeps_a_download_that_matches_its_checksum() {
        let dir = fixture("lsp-fetch");
        fs::write(dir.join("source"), "hello").unwrap();
        let url = file_uri(&dir.join("source"));
        let file = dir.join("server.tgz");
        fetch(&url, &file, HELLO_SHA512).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "hello");
    }

    #[test]
    fn fetch_discards_a_download_with_the_wrong_checksum() {
        let dir = fixture("lsp-fetch-wrong");
        fs::write(dir.join("source"), "tampered").unwrap();
        let url = file_uri(&dir.join("source"));
        let file = dir.join("server.tgz");
        let err = fetch(&url, &file, HELLO_SHA512).unwrap_err();
        assert!(err.contains("checksum"));
        assert!(!file.exists());
        assert!(!part(&file).exists());
    }

    #[test]
    fn fetch_reports_a_missing_download() {
        let dir = fixture("lsp-fetch-missing");
        let url = file_uri(&dir.join("nothing"));
        assert!(fetch(&url, &dir.join("server.tgz"), HELLO_SHA512).is_err());
    }

    #[test]
    fn unpack_replaces_a_leftover_partial_folder() {
        let dir = fixture("lsp-unpack");
        fs::create_dir_all(dir.join("package/lib")).unwrap();
        fs::write(dir.join("package/lib/tsc"), "binary").unwrap();
        let archive = dir.join("a.tgz");
        run(Command::new("/usr/bin/tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&dir)
            .arg("package"))
        .unwrap();
        let home = dir.join("typescript");
        fs::create_dir_all(part(&home).join("stale")).unwrap();
        unpack(&archive, &home).unwrap();
        assert_eq!(
            fs::read_to_string(home.join("package/lib/tsc")).unwrap(),
            "binary"
        );
        assert!(!home.join("stale").exists());
    }
}
