use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use super::Kind;

const TYPESCRIPT: &str = "7.0.2";
const TYPESCRIPT_ARM64: &str = "828c336abf4cc12fda456a7a7f76b8294ab34630198ceb2618d08ce8b713817ba6f9d05f82c05530df8082f38209b82e5f289c93a2c986906ccf131e6c9f2cc8";
const TYPESCRIPT_X64: &str = "499f716489ea02936534673db345b5552b24b5848e7bd705a8d388aa63751acf129a48ca65816dd35ec6e15c0fc404889ce0ee01d6d35bbb1788551ff3ddd180";
const PHPANTOM: &str = "1.1.0";
const PHPANTOM_ARM64: &str = "570dc29cbabff4129e9bb16704dd372c9104f3373db855d2642c0a8b096f1df6c2d446eaf6124115ce0f5b0e8d0ad07afae725073177c7043700a1ca60d75ec5";
const PHPANTOM_X64: &str = "065e5e10f932c09451033432d00f06783161054d6c626b88eeedf4581579587a3c3bc0235a865a19a6ad0b6f970e969af548956323dac269be55d876e2505c74";

/// Fetches a server on first use and returns its program. Each download is a pinned version, checked against a pinned SHA-512 before anything runs.
pub fn install(kind: Kind, servers: &Path) -> Result<PathBuf, String> {
    let arm = std::env::consts::ARCH == "aarch64";
    let (name, program, url, checksum) = match (kind, arm) {
        (Kind::TypeScript, true) => typescript("arm64", TYPESCRIPT_ARM64),
        (Kind::TypeScript, false) => typescript("x64", TYPESCRIPT_X64),
        (Kind::Php, true) => phpantom("aarch64", PHPANTOM_ARM64),
        (Kind::Php, false) => phpantom("x86_64", PHPANTOM_X64),
    };
    let home = servers.join(&name);
    let program = home.join(program);
    if program.is_file() {
        return Ok(program);
    }
    fs::create_dir_all(servers).map_err(|err| err.to_string())?;
    let archive = part(&servers.join(format!("{name}.tgz")));
    fetch(&url, &archive, checksum)?;
    let unpacked = unpack(&archive, &home);
    let _ = fs::remove_file(&archive);
    match unpacked {
        Err(_) if program.is_file() => Ok(program),
        unpacked => unpacked.map(|()| program),
    }
}

/// The folder name, the program inside the archive, the download address and its checksum.
type Download = (String, &'static str, String, &'static str);

fn typescript(arch: &str, checksum: &'static str) -> Download {
    let url = format!(
        "https://registry.npmjs.org/@typescript/typescript-darwin-{arch}/-/typescript-darwin-{arch}-{TYPESCRIPT}.tgz"
    );
    let name = format!("typescript-{TYPESCRIPT}-{arch}");
    (name, "package/lib/tsc", url, checksum)
}

fn phpantom(arch: &str, checksum: &'static str) -> Download {
    let url = format!(
        "https://github.com/PHPantom-dev/phpantom_lsp/releases/download/{PHPANTOM}/phpantom_lsp-{arch}-apple-darwin.tar.gz"
    );
    let name = format!("phpantom-{PHPANTOM}-{arch}");
    (name, "phpantom_lsp", url, checksum)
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
    fs::create_dir_all(&part).map_err(|err| err.to_string())?;
    let unpacked = run(Command::new("/usr/bin/tar")
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(&part))
    .and_then(|_| fs::rename(&part, home).map_err(|err| err.to_string()));
    if unpacked.is_err() {
        let _ = fs::remove_dir_all(&part);
    }
    unpacked
}

/// Unique to each call, so two installs of one server at once never share a temporary file. The loser of the final rename finds the winner's install in place.
fn part(path: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut name = path.as_os_str().to_owned();
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    name.push(format!(".{}-{next}.part", std::process::id()));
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
    use crate::language_servers::protocol::file_uri;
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
        let leftovers = fs::read_dir(&dir).unwrap().flatten();
        assert!(
            leftovers
                .into_iter()
                .all(|entry| !entry.file_name().to_string_lossy().ends_with(".part"))
        );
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
