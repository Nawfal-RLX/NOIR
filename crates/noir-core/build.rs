fn main() {
    // `sqlx::migrate!` embeds the SQL files at compile time; make Cargo notice edits.
    println!("cargo:rerun-if-changed=src/database/migrations");
}
