use super::*;

#[test]
fn versions_start_at_one_and_have_no_gaps() {
    for (index, migration) in MIGRATIONS.iter().enumerate() {
        assert_eq!(migration.version as usize, index + 1, "{}", migration.name);
    }
    assert_eq!(SCHEMA_VERSION as usize, MIGRATIONS.len());
}
