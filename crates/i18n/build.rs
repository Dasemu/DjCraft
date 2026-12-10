//! Embeds the optional translation catalogs (craft-i18n format) named by `CRAFT_I18N_DIR`, with
//! `craft-i18n-build` (storytold/craft-libs): `locales/<locale>/djcraft.tsv` and
//! the shared `common.tsv` of each locale that has DjCraft's catalog. Unset (CI, a plain
//! checkout), the table is empty and the interface is English. `CRAFT_I18N_REQUIRED=1` turns a
//! missing checkout into an error, for release builds.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if let Err(e) = craft_i18n_build::Catalogs::new("djcraft").write("craft_i18n.rs") {
        println!("cargo::error={e}");
    }
}
