// Migrations are embedded in the program: rebuild when one is added.
fn main() { println!("cargo:rerun-if-changed=migrations") }
