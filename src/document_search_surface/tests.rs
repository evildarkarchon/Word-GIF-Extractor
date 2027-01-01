//! Conformance tests for the real Document search surface.
//!
//! Their subject is that [`FilesystemSearchSurface`] reports what `std::fs`
//! reports, not that Document selection selects correctly — selection's
//! own behaviour is asserted against a declared surface with no disk behind it.
//! Only the cases an operating system alone can settle are kept here: the two
//! link kinds, the two link positions, the absent path, and the real
//! `std::fs::read_dir` traversal mechanics (lazy descent, depth bounds, depth
//! tracking, and unopenable directories). ADR-0031 and ADR-0037 add one more:
//! the file-name order the surface puts on both direct-only and recursive
//! traversals, which only means something against a filesystem that lists in
//! another order.
//!
//! One case is deliberately absent. An inspectable object that is neither a file
//! nor a directory — a fifo or a socket — cannot be staged portably on Windows,
//! so `InspectedKind::Other` is covered against the declared surface only.

use super::*;
use crate::test_support::{
    create_directory_link, create_file_symlink, remove_directory_link, remove_file_symlink,
    temp_test_dir,
};
use std::fs;

/// Collects one whole traversal, so a test can assert on what it did not yield.
fn traversed_paths(
    surface: &FilesystemSearchSurface,
    root: &Path,
    depth: TraversalDepth,
) -> Vec<PathBuf> {
    let mut traversal = surface.traverse(root, depth);
    let mut paths = Vec::new();
    while let Some(entry) = traversal.next_entry() {
        paths.push(
            entry
                .unwrap_or_else(|failure| {
                    panic!("traversal should not fail: {:?}", failure.error())
                })
                .into_path(),
        );
    }
    paths
}

#[test]
fn absent_path_is_not_found_by_either_inspection() {
    let absent = temp_test_dir("document-search-surface", "absent").join("missing.docx");

    assert_eq!(
        FilesystemSearchSurface
            .inspect(&absent)
            .expect_err("an absent path should not inspect")
            .kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(
        FilesystemSearchSurface
            .inspect_without_following(&absent)
            .expect_err("an absent path should not inspect without following")
            .kind(),
        io::ErrorKind::NotFound
    );
}

#[test]
fn link_whose_target_is_gone_inspects_only_without_following() {
    let temp_dir = temp_test_dir("document-search-surface", "broken-link");
    let removed_target = temp_dir.join("removed-target");
    let broken_link = temp_dir.join("broken-link");
    fs::create_dir_all(&removed_target).expect("link target should be creatable");
    create_directory_link(&removed_target, &broken_link);
    fs::remove_dir(&removed_target).expect("link target should be removable");

    // The pair of answers is the whole point: not-found followed, present
    // unfollowed, which is how a broken link stays distinct from an absent path.
    assert_eq!(
        FilesystemSearchSurface
            .inspect(&broken_link)
            .expect_err("a link whose target is gone should not inspect")
            .kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(
        FilesystemSearchSurface
            .inspect_without_following(&broken_link)
            .expect("a link whose target is gone should still be inspectable unfollowed"),
        InspectedKind::Other
    );

    remove_directory_link(&broken_link);
    fs::remove_dir_all(temp_dir).expect("temporary test directory should be removable");
}

#[test]
fn requested_directory_link_is_followed_by_inspection_and_traversal() {
    let temp_dir = temp_test_dir("document-search-surface", "requested-directory-link");
    let target = temp_dir.join("target");
    let nested_target = target.join("nested");
    let requested_link = temp_dir.join("requested-link");
    fs::create_dir_all(&nested_target).expect("link target should be creatable");
    fs::write(target.join("linked.docx"), []).expect("linked DOCX should be writable");
    fs::write(nested_target.join("deeper.docx"), [])
        .expect("nested linked DOCX should be writable");
    create_directory_link(&target, &requested_link);

    assert_eq!(
        FilesystemSearchSurface
            .inspect(&requested_link)
            .expect("a requested directory link should inspect"),
        InspectedKind::Directory
    );
    // Entries are named under the link the caller asked about, not under its
    // target, in both direct-only and recursive traversals.
    assert_eq!(
        traversed_paths(
            &FilesystemSearchSurface,
            &requested_link,
            TraversalDepth::DirectOnly,
        ),
        vec![
            requested_link.join("linked.docx"),
            requested_link.join("nested"),
        ]
    );
    assert_eq!(
        traversed_paths(
            &FilesystemSearchSurface,
            &requested_link,
            TraversalDepth::Recursive,
        ),
        vec![
            requested_link.join("linked.docx"),
            requested_link.join("nested"),
            requested_link.join("nested").join("deeper.docx"),
        ]
    );

    remove_directory_link(&requested_link);
    fs::remove_dir_all(temp_dir).expect("temporary test directory should be removable");
}

#[test]
fn nested_directory_link_is_enumerated_but_not_descended_into() {
    let temp_dir = temp_test_dir("document-search-surface", "nested-directory-link");
    let requested_directory = temp_dir.join("requested");
    let target_directory = temp_dir.join("target");
    let nested_link = requested_directory.join("nested-link");
    fs::create_dir_all(&requested_directory).expect("requested directory should be creatable");
    fs::create_dir_all(&target_directory).expect("link target should be creatable");
    fs::write(target_directory.join("outside.docx"), [])
        .expect("linked-directory DOCX should be writable");
    create_directory_link(&target_directory, &nested_link);

    // The link is yielded, its contents are not, and it does not enumerate as a
    // directory — which is what stops a traversal widening its scope through one.
    for depth in [TraversalDepth::DirectOnly, TraversalDepth::Recursive] {
        let mut traversal = FilesystemSearchSurface.traverse(&requested_directory, depth);
        let entry = traversal
            .next_entry()
            .expect("the nested link should be enumerated")
            .unwrap_or_else(|failure| panic!("traversal should not fail: {:?}", failure.error()));
        assert_eq!(entry.path(), nested_link, "depth: {depth:?}");
        assert_eq!(entry.depth(), 1, "depth: {depth:?}");
        assert!(!entry.is_directory(), "depth: {depth:?}");
        assert!(traversal.next_entry().is_none(), "depth: {depth:?}");
    }
    assert_eq!(
        FilesystemSearchSurface
            .inspect(&nested_link)
            .expect("a nested directory link should still inspect"),
        InspectedKind::Directory
    );

    remove_directory_link(&nested_link);
    fs::remove_dir_all(temp_dir).expect("temporary test directory should be removable");
}

#[test]
fn nested_file_link_inspects_as_a_file() {
    let temp_dir = temp_test_dir("document-search-surface", "nested-file-link");
    let requested_directory = temp_dir.join("requested");
    let target_directory = temp_dir.join("targets");
    let target = target_directory.join("target.docx");
    let linked_document = requested_directory.join("linked.docx");
    fs::create_dir_all(&requested_directory).expect("requested directory should be creatable");
    fs::create_dir_all(&target_directory).expect("target directory should be creatable");
    fs::write(&target, []).expect("linked DOCX target should be writable");
    if !create_file_symlink(&target, &linked_document) {
        eprintln!("skipping file-link inspection: Windows denied symlink creation");
        fs::remove_dir_all(temp_dir).expect("temporary test directory should be removable");
        return;
    }

    assert_eq!(
        FilesystemSearchSurface
            .inspect(&linked_document)
            .expect("a nested file link should inspect"),
        InspectedKind::File
    );
    assert_eq!(
        FilesystemSearchSurface
            .inspect_without_following(&linked_document)
            .expect("a nested file link should inspect without following"),
        InspectedKind::Other
    );
    for depth in [TraversalDepth::DirectOnly, TraversalDepth::Recursive] {
        assert_eq!(
            traversed_paths(&FilesystemSearchSurface, &requested_directory, depth),
            vec![linked_document.clone()],
            "depth: {depth:?}"
        );
    }

    remove_file_symlink(&linked_document);
    fs::remove_dir_all(temp_dir).expect("temporary test directory should be removable");
}

#[test]
fn file_name_order_folds_case_and_breaks_ties_by_exact_bytes() {
    let mut names =
        ["b.epub", "_x.epub", "Z.epub", "a.epub", "B.epub", "A.epub"].map(std::ffi::OsString::from);
    names.sort_by(|a, b| file_name_order(a, b));

    // Folding to uppercase, as NTFS does, puts `_` (0x5F) after every letter
    // rather than between the cases; only names equal once folded fall back to
    // their bytes, which puts the uppercase spelling first.
    assert_eq!(
        names,
        ["A.epub", "a.epub", "B.epub", "b.epub", "Z.epub", "_x.epub"].map(std::ffi::OsString::from)
    );
}

#[test]
fn direct_only_and_recursive_traversal_both_yield_file_name_order() {
    let temp_dir = temp_test_dir("document-search-surface", "file-name-order");
    let root = temp_dir.join("library");
    let nested = root.join("m");
    fs::create_dir_all(&nested).expect("nested directory should be creatable");
    // Created against the expected order, so a filesystem that lists in creation
    // order fails as surely as ext4, which lists in hash order. NTFS already
    // lists in this order, so on Windows the comparator test above is the guard.
    for name in ["c.docx", "B.docx", "a.docx"] {
        fs::write(root.join(name), []).expect("DOCX should be writable");
    }
    for name in ["y.docx", "X.docx"] {
        fs::write(nested.join(name), []).expect("nested DOCX should be writable");
    }

    // DirectOnly stops at depth 1 and yields none of `nested`'s children.
    assert_eq!(
        traversed_paths(&FilesystemSearchSurface, &root, TraversalDepth::DirectOnly),
        ["a.docx", "B.docx", "c.docx", "m"].map(|name| root.join(name))
    );
    assert_eq!(
        traversed_paths(&FilesystemSearchSurface, &root, TraversalDepth::Recursive),
        [
            root.join("a.docx"),
            root.join("B.docx"),
            root.join("c.docx"),
            nested.clone(),
            nested.join("X.docx"),
            nested.join("y.docx"),
        ]
    );

    fs::remove_dir_all(temp_dir).expect("temporary test directory should be removable");
}

#[test]
fn traversing_an_absent_path_or_regular_file_fails_once_at_depth_zero() {
    let temp_dir = temp_test_dir("document-search-surface", "unopenable-roots");
    fs::create_dir_all(&temp_dir).expect("temporary test directory should be creatable");
    let absent = temp_dir.join("missing");
    let regular_file = temp_dir.join("single.docx");
    fs::write(&regular_file, []).expect("regular file should be writable");

    for depth in [TraversalDepth::DirectOnly, TraversalDepth::Recursive] {
        let mut absent_traversal = FilesystemSearchSurface.traverse(&absent, depth);
        let absent_failure = absent_traversal
            .next_entry()
            .expect("traversing an absent root should yield one failure")
            .err()
            .expect("traversing an absent root should fail");
        assert_eq!(absent_failure.depth(), 0, "depth: {depth:?}");
        assert_eq!(
            absent_failure.path(),
            Some(absent.as_path()),
            "depth: {depth:?}"
        );
        assert_eq!(
            absent_failure.error().kind(),
            io::ErrorKind::NotFound,
            "depth: {depth:?}"
        );
        assert!(
            !absent_failure
                .error()
                .to_string()
                .contains(&absent.display().to_string()),
            "traversal failure should carry the raw io::Error without repeating the path: {}",
            absent_failure.error()
        );
        assert!(absent_traversal.next_entry().is_none(), "depth: {depth:?}");

        let mut file_traversal = FilesystemSearchSurface.traverse(&regular_file, depth);
        let file_failure = file_traversal
            .next_entry()
            .expect("traversing a regular file root should yield one failure")
            .err()
            .expect("traversing a regular file root should fail");
        assert_eq!(file_failure.depth(), 0, "depth: {depth:?}");
        assert_eq!(
            file_failure.path(),
            Some(regular_file.as_path()),
            "depth: {depth:?}"
        );
        assert!(
            !file_failure.error().to_string().is_empty(),
            "depth: {depth:?}"
        );
        assert!(
            !file_failure
                .error()
                .to_string()
                .contains(&regular_file.display().to_string()),
            "traversal failure should carry the raw io::Error without repeating the path: {}",
            file_failure.error()
        );
        assert!(file_traversal.next_entry().is_none(), "depth: {depth:?}");
    }

    fs::remove_dir_all(temp_dir).expect("temporary test directory should be removable");
}

#[test]
fn skip_current_dir_abandons_a_directory_without_opening_it_and_is_a_no_op_elsewhere() {
    let temp_dir = temp_test_dir("document-search-surface", "skip-current-dir");
    let root = temp_dir.join("library");
    let skipped = root.join("b-skipped");
    let skipped_deep = skipped.join("deeper");
    let stale_removed = root.join("c-stale");
    let kept = root.join("d-kept");
    fs::create_dir_all(&skipped_deep).expect("skipped subtree should be creatable");
    fs::create_dir_all(&stale_removed).expect("stale directory should be creatable");
    fs::create_dir_all(&kept).expect("kept directory should be creatable");
    fs::write(root.join("a.docx"), []).expect("root file should be writable");
    fs::write(skipped.join("inside.docx"), []).expect("skipped file should be writable");
    fs::write(skipped_deep.join("leaf.docx"), []).expect("deep skipped file should be writable");
    fs::write(kept.join("kept.docx"), []).expect("kept file should be writable");
    fs::write(root.join("z.docx"), []).expect("trailing sibling should be writable");

    let mut traversal = FilesystemSearchSurface.traverse(&root, TraversalDepth::Recursive);
    // Calling skip_current_dir before the first entry must not drop the root.
    traversal.skip_current_dir();

    let mut yielded = Vec::new();
    while let Some(entry_result) = traversal.next_entry() {
        let entry = entry_result
            .unwrap_or_else(|failure| panic!("traversal should not fail: {:?}", failure.error()));
        let path = entry.into_path();
        if path == root.join("a.docx") {
            // Skipping after a non-directory entry is a harmless no-op.
            traversal.skip_current_dir();
        } else if path == skipped {
            traversal.skip_current_dir();
        } else if path == stale_removed {
            // Removing the directory before skipping proves skip_current_dir
            // cancels descent before std::fs::read_dir is ever called.
            fs::remove_dir(&stale_removed).expect("unopened directory should be removable");
            traversal.skip_current_dir();
        }
        yielded.push(path);
    }

    assert_eq!(
        yielded,
        vec![
            root.join("a.docx"),
            skipped,
            stale_removed,
            kept.clone(),
            kept.join("kept.docx"),
            root.join("z.docx"),
        ]
    );

    fs::remove_dir_all(temp_dir).expect("temporary test directory should be removable");
}

#[test]
fn recursive_traversal_tracks_depth_and_unwinds_to_shallower_siblings() {
    let temp_dir = temp_test_dir("document-search-surface", "depth-unwinding");
    let root = temp_dir.join("library");
    let branch = root.join("b-branch");
    let nested_empty = branch.join("a-empty");
    let deep = branch.join("b-deep");
    let root_empty = root.join("c-empty");
    fs::create_dir_all(&nested_empty).expect("nested empty directory should be creatable");
    fs::create_dir_all(&deep).expect("deep directory should be creatable");
    fs::create_dir_all(&root_empty).expect("root empty directory should be creatable");
    fs::write(root.join("a.docx"), []).expect("root file should be writable");
    fs::write(deep.join("leaf.docx"), []).expect("depth-3 file should be writable");
    fs::write(branch.join("c-sibling.docx"), []).expect("depth-2 sibling should be writable");
    fs::write(root.join("d-tail.docx"), []).expect("depth-1 trailing file should be writable");

    let mut traversal = FilesystemSearchSurface.traverse(&root, TraversalDepth::Recursive);
    let mut observed = Vec::new();
    while let Some(entry_result) = traversal.next_entry() {
        let entry = entry_result
            .unwrap_or_else(|failure| panic!("traversal should not fail: {:?}", failure.error()));
        observed.push((
            entry.path().to_path_buf(),
            entry.depth(),
            entry.is_directory(),
        ));
    }

    assert_eq!(
        observed,
        vec![
            (root.join("a.docx"), 1, false),
            (branch.clone(), 1, true),
            (nested_empty, 2, true),
            (deep.clone(), 2, true),
            (deep.join("leaf.docx"), 3, false),
            (branch.join("c-sibling.docx"), 2, false),
            (root_empty, 1, true),
            (root.join("d-tail.docx"), 1, false),
        ]
    );

    fs::remove_dir_all(temp_dir).expect("temporary test directory should be removable");
}

#[test]
fn unopenable_nested_directory_reports_its_depth_and_continues_to_siblings() {
    let temp_dir = temp_test_dir("document-search-surface", "nested-open-failure");
    let root = temp_dir.join("library");
    let vanished = root.join("a-vanished");
    let sibling = root.join("b-sibling.docx");
    fs::create_dir_all(&vanished).expect("nested directory should be creatable");
    fs::write(&sibling, []).expect("sibling file should be writable");

    let mut traversal = FilesystemSearchSurface.traverse(&root, TraversalDepth::Recursive);
    let first = traversal
        .next_entry()
        .expect("vanished directory should be enumerated first")
        .unwrap_or_else(|failure| {
            panic!("root enumeration should not fail: {:?}", failure.error())
        });
    assert_eq!(first.path(), vanished);
    assert_eq!(first.depth(), 1);
    assert!(first.is_directory());

    // Remove the directory before the next step opens it lazily.
    fs::remove_dir(&vanished).expect("unopened directory should be removable");

    let failure = traversal
        .next_entry()
        .expect("descending into the removed directory should yield a failure")
        .err()
        .expect("descending into the removed directory should fail");
    assert_eq!(failure.depth(), 1);
    assert_eq!(failure.path(), Some(vanished.as_path()));
    assert_eq!(failure.error().kind(), io::ErrorKind::NotFound);
    assert!(
        !failure
            .error()
            .to_string()
            .contains(&vanished.display().to_string()),
        "nested failure should carry the raw io::Error without repeating the path: {}",
        failure.error()
    );

    let next = traversal
        .next_entry()
        .expect("traversal should continue to later siblings after a nested open failure")
        .unwrap_or_else(|failure| panic!("sibling entry should not fail: {:?}", failure.error()));
    assert_eq!(next.path(), sibling);
    assert_eq!(next.depth(), 1);
    assert!(!next.is_directory());
    assert!(traversal.next_entry().is_none());

    fs::remove_dir_all(temp_dir).expect("temporary test directory should be removable");
}

#[test]
fn direct_only_traversal_reports_directories_without_opening_them() {
    let temp_dir = temp_test_dir("document-search-surface", "direct-only-no-open");
    let root = temp_dir.join("library");
    let first_child_dir = root.join("a-child-dir");
    let second_child_dir = root.join("c-child-dir");
    let sibling_file = root.join("b-sibling.docx");
    let trailing_file = root.join("d-tail.docx");
    fs::create_dir_all(&first_child_dir).expect("first child directory should be creatable");
    fs::create_dir_all(&second_child_dir).expect("second child directory should be creatable");
    fs::write(first_child_dir.join("nested.docx"), []).expect("nested file should be writable");
    fs::write(&sibling_file, []).expect("sibling file should be writable");
    fs::write(second_child_dir.join("hidden.docx"), [])
        .expect("second nested file should be writable");
    fs::write(&trailing_file, []).expect("trailing file should be writable");

    let mut traversal = FilesystemSearchSurface.traverse(&root, TraversalDepth::DirectOnly);

    let first = traversal
        .next_entry()
        .expect("first child directory should be yielded")
        .unwrap_or_else(|failure| panic!("traversal should not fail: {:?}", failure.error()));
    assert_eq!(first.path(), first_child_dir);
    assert_eq!(first.depth(), 1);
    assert!(first.is_directory());

    // Removing the directory without calling skip_current_dir proves DirectOnly
    // never queued it to open on the next step.
    fs::remove_dir_all(&first_child_dir).expect("unopened child directory should be removable");

    let second = traversal
        .next_entry()
        .expect("sibling file should follow without trying to open the removed child directory")
        .unwrap_or_else(|failure| panic!("traversal should not fail: {:?}", failure.error()));
    assert_eq!(second.path(), sibling_file);
    assert_eq!(second.depth(), 1);
    assert!(!second.is_directory());

    let third = traversal
        .next_entry()
        .expect("second child directory should be yielded")
        .unwrap_or_else(|failure| panic!("traversal should not fail: {:?}", failure.error()));
    assert_eq!(third.path(), second_child_dir);
    assert_eq!(third.depth(), 1);
    assert!(third.is_directory());
    // Calling skip_current_dir under DirectOnly is a harmless no-op.
    traversal.skip_current_dir();

    let fourth = traversal
        .next_entry()
        .expect("trailing file should follow after skip_current_dir in DirectOnly mode")
        .unwrap_or_else(|failure| panic!("traversal should not fail: {:?}", failure.error()));
    assert_eq!(fourth.path(), trailing_file);
    assert_eq!(fourth.depth(), 1);
    assert!(!fourth.is_directory());
    assert!(traversal.next_entry().is_none());

    fs::remove_dir_all(temp_dir).expect("temporary test directory should be removable");
}
