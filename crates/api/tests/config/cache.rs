use super::*;
use santi_api::provider::Caches;

const RULE: &str = "[caches.trial]\nprovider='gateway'\naccess='primary'\nmodel='example-model'\n";

#[test]
fn routes() {
    assert!(read("").caches.is_empty());
    let held = read(RULE);
    assert!(held.windows.is_empty());
    assert!(Caches::new(held.caches).is_ok());
    let duplicate = format!("{RULE}{}", RULE.replace("trial", "twin"));
    assert!(
        Caches::new(read(&duplicate).caches).is_err_and(|e| e.contains("caches.twin: duplicate"))
    );
    for (field, invalid) in [
        ("trial", "' '"),
        ("gateway", "Gateway"),
        ("primary", "a/b"),
        ("example-model", " "),
        ("example-model", " leading"),
    ] {
        let held = read(&RULE.replace(field, invalid));
        assert!(Caches::new(held.caches).is_err_and(|e| e.contains("caches.")));
    }
}

#[test]
fn strict() {
    for text in [
        format!("{RULE}mode='global'\n"),
        RULE.replace("model='example-model'", ""),
    ] {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(text.as_bytes()).unwrap();
        assert!(radicula_config::load::<ConfigPartial>(file.path()).is_err());
    }
}
