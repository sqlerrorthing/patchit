//! The side table of unique fields with JVMTI object tags.

mod side;

#[test]
fn side_table_with_object_tags() {
    side::run(true);
}
