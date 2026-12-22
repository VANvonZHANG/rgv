use super::*;
use flate2::{Compression, write::GzEncoder};
use rattler_digest::compute_bytes_digest;
use serde_json::json;

#[test]
fn selects_one_exact_official_host_archive() {
    let entry = json!({
        "version": "1.12.7", "kind": "archive", "extension": "tar.gz",
        "arch": "x86_64", "os": "linux", "triplet": "x86_64-linux-gnu",
        "url": "https://julialang-s3.julialang.org/bin/julia.tar.gz",
        "sha256": "ab".repeat(32), "size": 42,
    });
    let select = |files: &[&serde_json::Value]| {
        let index = json!({"1.12.7": {"stable": true, "files": files}});
        Archive::select(
            &serde_json::to_vec(&index).unwrap(),
            Release::parse("1.12.7").unwrap(),
        )
    };
    for (field, value) in [
        ("version", "1.12.6"),
        ("triplet", "x86_64-linux-musl"),
        ("os", "freebsd"),
        ("arch", "aarch64"),
        ("kind", "installer"),
        ("extension", "zip"),
    ] {
        let mut other = entry.clone();
        other[field] = json!(value);
        other["size"] = json!(1);
        assert!(select(&[&other]).is_err(), "{field}");
        assert_eq!(select(&[&other, &entry]).unwrap().size, 42);
    }
    assert!(select(&[&entry, &entry]).is_err());
    let mut bad = entry.clone();
    bad["url"] = json!("https://julialang-s3.julialang.org.example.org/julia.tar.gz");
    assert!(select(&[&bad]).is_err());
    bad = entry;
    bad["sha256"] = json!("1234");
    assert!(select(&[&bad]).is_err());
}

fn distribution(version: &str, platform: &str, uuid: &str) -> Vec<u8> {
    let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    let mut add = |path: &str, contents: &str, mode| {
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(mode);
        tar.append_data(
            &mut header,
            format!("julia-1.12.7/{path}"),
            contents.as_bytes(),
        )
        .unwrap();
    };
    add(
        "include/julia/julia_version.h",
        "#define JULIA_VERSION_STRING \"1.12.7\"\n",
        0o644,
    );
    add(
        "share/julia/stdlib/v1.12/TOML/Project.toml",
        &format!("uuid = '{uuid}'\nversion = '1.0.3'"),
        0o644,
    );
    add(
        "bin/julia",
        &format!(
            "#!/bin/sh\nprintf '%s\\n' '{version}' '{platform}' \"$PWD/bin\" \"$PWD/share/julia/stdlib/v1.12/TOML\"\n"
        ),
        0o755,
    );
    tar.into_inner().unwrap().finish().unwrap()
}

#[test]
fn only_publishes_a_verified_distribution_without_overwriting_an_installation() {
    let tmp = tempfile::tempdir().unwrap();
    let parent = tmp.path().canonicalize().unwrap();
    let dest = parent.join("installed");
    let install = |bytes: &[u8], digest, lock| {
        let stage = tempfile::tempdir_in(&parent).unwrap();
        let archive = Archive {
            version: Release::parse("1.12.7").unwrap(),
            url: Url::parse(INDEX).unwrap(),
            sha256: digest,
            size: bytes.len() as u64,
            metadata: Vec::new(),
        };
        let mut file =
            HashingWriter::<_, Sha256>::new(tempfile::tempfile_in(stage.path()).unwrap());
        file.write_all(bytes).unwrap();
        let result = archive
            .verified_file(file.finalize())
            .and_then(|file| archive.publish(file, stage.path(), &dest, lock));
        if digest != compute_bytes_digest::<Sha256>(bytes) {
            assert_eq!(fs::read_dir(stage.path()).unwrap().count(), 0);
        }
        result
    };
    let uuid = "fa267f1f-6049-4f14-aa54-33bafae1ed76";
    let valid = distribution("1.12.7", TARGET, uuid);
    let digest = compute_bytes_digest::<Sha256>(&valid);
    let error = install(&valid, Sha256Hash::default(), None).unwrap_err();
    assert!(error.to_string().contains("SHA-256"));
    assert!(!dest.exists());
    for (bytes, expected) in [
        (distribution("1.12.6", TARGET, uuid), "1.12.6"),
        (distribution("1.12.7", "x86_64-linux-musl", uuid), "musl"),
        (
            distribution("1.12.7", TARGET, "00000000-0000-0000-0000-000000000000"),
            "TOML",
        ),
    ] {
        let error = install(&bytes, compute_bytes_digest::<Sha256>(&bytes), None).unwrap_err();
        assert!(error.to_string().contains(expected), "{error:#}");
        assert!(!dest.exists());
    }
    fs::write(
        parent.join("Project.toml"),
        format!("[deps]\nTOML = '{uuid}'"),
    )
    .unwrap();
    let hash = locked::hash_for(&parent, &Release::parse("1.12.7").unwrap()).unwrap();
    let lock = |version: &str| {
        let manifest = format!(
            "julia_version = '1.12.7'
             manifest_format = '2.0'
             project_hash = '{hash}'
             [[deps.TOML]]
             uuid = '{uuid}'
             version = '{version}'"
        );
        fs::write(parent.join("Manifest.toml"), manifest).unwrap();
        locked::read_for_install(&parent).unwrap().lock.unwrap()
    };
    let error = install(&valid, digest, Some(lock("1.0.2"))).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("does not match bundled TOML 1.0.3"),
        "{error:#}"
    );
    assert!(!dest.exists());
    fs::create_dir(&dest).unwrap();
    assert!(install(&valid, digest, None).is_err());
    fs::remove_dir(&dest).unwrap();
    install(&valid, digest, Some(lock("1.0.3"))).unwrap();
    assert!(dest.join("bin/julia").is_file());
}
