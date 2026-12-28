//! Scratch names, as the app's `WorkspaceModel.nextScratchName`.

use zetty_agent_core::scratch::next_name;

#[test]
fn the_first_free_scratch_name_is_taken() {
    assert_eq!(next_name(&[]), "scratch");
    let taken = ["scratch".to_owned(), "scratch 3".to_owned()];
    assert_eq!(next_name(&taken), "scratch 2");
    let taken = ["scratch".to_owned(), "scratch 2".to_owned()];
    assert_eq!(next_name(&taken), "scratch 3");
    assert_eq!(next_name(&["scratch 2".to_owned()]), "scratch");
}
