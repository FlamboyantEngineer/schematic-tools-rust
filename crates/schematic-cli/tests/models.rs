//! Refuse protected files before listing or extracting their models.

mod fixture;

#[test]
fn refuses_encrypted_models_before_printing_them() {
    let job = fixture::Dir::new();
    job.write(
        "locked.lib",
        ".subckt SAMPLE a b\n$CDNENCSTART_ADV2\n.ends SAMPLE\n",
    );
    let path = job.0.join("locked.lib");
    let name = path.to_str().unwrap();
    for args in [
        &["models", name][..],
        &["models", name, "--extract", "SAMPLE"],
    ] {
        let (out, err) = job.run(1, args);
        assert_eq!(out, "", "{args:?}");
        assert!(err.contains("encrypted"), "{args:?}: {err}");
    }
}
