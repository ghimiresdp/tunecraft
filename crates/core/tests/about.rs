//! The About report against fake roots.

use std::path::Path;

use tunecraft_core::{about::About, ctx::Ctx, platform::InitSystem};

fn fixture(name: &str) -> Ctx {
    Ctx::new(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .unwrap()
}

fn field(about: &About, label: &str) -> String {
    about
        .sections()
        .into_iter()
        .flat_map(|s| s.fields)
        .find(|(l, _)| *l == label)
        .map(|(_, v)| v)
        .unwrap_or_else(|| panic!("no field `{label}`"))
}

#[test]
fn reports_zram_swap_without_a_known_provider() {
    let about = About::gather(&fixture("ubuntu-zram"));
    assert_eq!(about.system.init, InitSystem::Systemd);
    assert_eq!(about.system.swaps.len(), 1);
    assert!(about.system.swaps[0].is_zram());
    assert!(field(&about, "zram provider").starts_with("unknown"));
    assert_eq!(field(&about, "Swap"), "/dev/zram0 (zram, 8.0 GiB)");
    assert_eq!(about.tunecraft.backend, Some("systemd"));
    assert!(about.tunecraft.root.is_some(), "a fixture is not the host");
}

#[test]
fn reports_missing_backend_and_swap() {
    let about = About::gather(&fixture("alpine-openrc"));
    assert_eq!(about.system.init, InitSystem::OpenRc);
    assert_eq!(about.tunecraft.backend, None);
    assert_eq!(field(&about, "Swap"), "none");
    assert_eq!(field(&about, "zram provider"), "none");
    // Not in the fixture, and not taken from the host either.
    assert_eq!(field(&about, "Kernel"), "unknown");
    assert_eq!(field(&about, "Architecture"), "unknown");
}
