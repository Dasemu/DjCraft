//! Writes the built-in generic mapping as TOML: `cargo run -p djcraft-midi --example export_default_mapping > mapping.toml`
fn main() {
    print!("{}", djcraft_midi::mapping::default_mapping().to_toml());
}
