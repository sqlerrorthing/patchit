//! The fallback side table of unique fields (identity hash codes and weak
//! references).

mod side;

#[test]
fn side_table_with_identity_hashes() {
    // Safety: set before the JVM (or any other thread) starts.
    unsafe { std::env::set_var("PATCHIT_UNIQUE_NO_TAGS", "1") };
    side::run(false);
}
