//! Refuse protected files before listing or extracting their models.

use std::process::Command;

#[test]
fn refuses_encrypted_models_before_printing_them() {
    let path = std::env::temp_dir().join(format!("schtool-locked-{}.lib", std::process::id()));
    std::fs::write(
        &path,
        ".subckt SAMPLE a b\n$CDNENCSTART_ADV2\n.ends SAMPLE\n",
    )
    .unwrap();
    let results = [vec![], vec!["--extract", "SAMPLE"]].map(|flags| {
        Command::new(env!("CARGO_BIN_EXE_schtool"))
            .arg("models")
            .arg(&path)
            .args(flags)
            .output()
            .unwrap()
    });
    std::fs::remove_file(path).unwrap();
    for result in results {
        assert!(!result.status.success());
        assert_eq!(result.stdout, b"");
        assert!(String::from_utf8_lossy(&result.stderr).contains("encrypted"));
    }
}
