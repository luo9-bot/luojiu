use super::*;

#[test]
fn diff_marks_local_removal_and_builtin_addition() {
    let diff = diff_lines("a\nlocal\nc", "a\nnew\nc");
    assert!(
        diff.iter()
            .any(|line| line.kind == DiffKind::Removed && line.text == "local")
    );
    assert!(
        diff.iter()
            .any(|line| line.kind == DiffKind::Added && line.text == "new")
    );
}

#[test]
fn merge_keeps_disjoint_local_and_builtin_lines() {
    let merged = merge_keep_local("a\nlocal\nc", "a\nnew\nc");
    assert_eq!(merged.conflicts, 1);
    assert!(merged.content.contains("local"));
    assert!(merged.content.contains("new"));
}

#[test]
fn merge_without_conflict_applies_new_builtin_lines() {
    let merged = merge_keep_local("a\nc", "a\nb\nc");
    assert_eq!(merged.conflicts, 0);
    assert_eq!(merged.content, "a\nb\nc");
}
