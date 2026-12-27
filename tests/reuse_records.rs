use std::process::Command;

#[test]
fn reuse_records_are_portable_and_need_no_installed_runtime() {
    let temp = tempfile::tempdir().unwrap();
    let record: serde_json::Value =
        serde_json::from_str(include_str!("../src/resolver/reuse/zstd.json")).unwrap();
    let iconv: serde_json::Value =
        serde_json::from_str(include_str!("../src/resolver/reuse/libiconv.json")).unwrap();
    let expected = [record, iconv];
    for name in ["Demo", "Analysis"] {
        let project = temp.path().join(name);
        std::fs::create_dir(&project).unwrap();
        std::fs::write(project.join("Project.toml"), format!("name = \"{name}\"\n")).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_rgv"))
            .env_clear()
            .current_dir(&project)
            .args(["reuse", "records"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let records: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(records, expected);
        assert_eq!(std::fs::read_dir(project).unwrap().count(), 1);
    }
}
