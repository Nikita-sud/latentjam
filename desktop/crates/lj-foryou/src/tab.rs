// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The page's pure display rules (port of the testable parts of `ForYouTab.kt`, composeApp).

/// `sectionCardsOnScreen`: whether a section's cards are on screen, from the section's place in
/// the page's column. Its heading is on top and the cards fill the rest, so the section's middle
/// is in the cards; it counts while that middle is within the visible span (`viewport_end`
/// without what the player floats over).
pub fn section_cards_on_screen(
    item_offset: i32,
    item_size: i32,
    viewport_start: i32,
    viewport_end: i32,
) -> bool {
    let middle = item_offset + item_size / 2;
    item_size > 0 && (viewport_start..viewport_end).contains(&middle)
}

#[cfg(test)]
mod tests {
    use super::*;

    // ForYouBuilderTest.aSectionsCardsCountAsShownOnlyWhileTheyAreOnScreen
    #[test]
    fn a_sections_cards_count_as_shown_only_while_they_are_on_screen() {
        // A column 2000 px tall, the lowest 300 under the floating player: the visible span ends at 1700.
        assert!(!section_cards_on_screen(1650, 600, 0, 1700));
        // Composed ahead of a scroll, wholly past the edge.
        assert!(!section_cards_on_screen(2000, 600, 0, 1700));
        // Scrolled in: the cards are in view.
        assert!(section_cards_on_screen(1000, 600, 0, 1700));
        assert!(section_cards_on_screen(0, 600, 0, 1700));
        // Scrolled off the top, only its last strip left.
        assert!(!section_cards_on_screen(-500, 600, 0, 1700));
        assert!(!section_cards_on_screen(100, 0, 0, 1700));
    }
}
