// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A part of a long list that is built and laid out once and kept while what it is made from
//! stays the same. The rows of a list whose lines wrap have heights known only once they are laid
//! out, so such a list cannot leave out the rows out of view (`vlist` needs the heights before);
//! made of parts like this one, it costs no more than comparing its texts when nothing in it
//! changed, and a change builds only the parts it is in.

use std::borrow::Borrow;

use iced::advanced::graphics::text::{font_system, Version};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{tree, Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::mouse;
use iced::{Element, Event, Length, Rectangle, Size};

type Build<S: ?Sized, K, Message> = fn(&S, &K) -> Element<'static, Message>;

struct Kept<'a, S: ToOwned + ?Sized, K, Message> {
    of: &'a S,
    with: K,
    build: Build<S, K, Message>,
}

/// `build(of, with)`, as wide as there is room and as high as it needs, built anew only when `of`
/// or `with` is another. All that the content depends on must be in these two; it may have no
/// overlay (no tooltip).
pub fn kept<'a, S, K, Message>(
    of: &'a S,
    with: K,
    build: Build<S, K, Message>,
) -> Element<'a, Message>
where
    S: ToOwned + PartialEq + ?Sized,
    S::Owned: 'static,
    K: Clone + PartialEq + 'static,
    Message: 'static,
{
    Element::new(Kept { of, with, build })
}

/// The content and what it was built from.
struct Stored<O, K, Message> {
    of: O,
    with: K,
    content: Element<'static, Message>,
    tree: Tree,
    /// Its layout, and what that was made for.
    laid: Option<(layout::Limits, Version, layout::Node)>,
}

impl<S, K, Message> Kept<'_, S, K, Message>
where
    S: ToOwned + PartialEq + ?Sized,
    K: Clone + PartialEq,
{
    fn stored(&self) -> Stored<S::Owned, K, Message> {
        let content = (self.build)(self.of, &self.with);
        Stored {
            of: self.of.to_owned(),
            with: self.with.clone(),
            tree: Tree::new(&content),
            content,
            laid: None,
        }
    }
}

impl<S, K, Message> Widget<Message, iced::Theme, iced::Renderer> for Kept<'_, S, K, Message>
where
    S: ToOwned + PartialEq + ?Sized,
    S::Owned: 'static,
    K: Clone + PartialEq + 'static,
    Message: 'static,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Stored<S::Owned, K, Message>>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(self.stored())
    }

    fn diff(&self, tree: &mut Tree) {
        let stored = tree.state.downcast_mut::<Stored<S::Owned, K, Message>>();
        let of = <S::Owned as Borrow<S>>::borrow(&stored.of);
        if of == self.of && stored.with == self.with {
            return;
        }
        stored.content = (self.build)(self.of, &self.with);
        stored.of = self.of.to_owned();
        stored.with = self.with.clone();
        stored.laid = None;
        // Its rows keep their state: the words that did not change are not shaped again.
        stored.tree.diff(&stored.content);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let stored = tree.state.downcast_mut::<Stored<S::Owned, K, Message>>();
        // Text is measured anew once another font is there.
        let fonts = font_system().read().expect("font system").version();
        match &stored.laid {
            Some((l, f, node)) if l == limits && *f == fonts => node.clone(),
            _ => {
                let content = stored.content.as_widget_mut();
                let node = content.layout(&mut stored.tree, renderer, limits);
                stored.laid = Some((*limits, fonts, node.clone()));
                node
            }
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let stored = tree.state.downcast_mut::<Stored<S::Owned, K, Message>>();
        let content = stored.content.as_widget_mut();
        content.operate(&mut stored.tree, layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let stored = tree.state.downcast_mut::<Stored<S::Owned, K, Message>>();
        stored.content.as_widget_mut().update(
            &mut stored.tree,
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let stored = tree.state.downcast_ref::<Stored<S::Owned, K, Message>>();
        let content = stored.content.as_widget();
        content.mouse_interaction(&stored.tree, layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let stored = tree.state.downcast_ref::<Stored<S::Owned, K, Message>>();
        stored.content.as_widget().draw(
            &stored.tree,
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        static BUILT: Cell<usize> = const { Cell::new(0) };
    }

    fn build(words: &str, times: &usize) -> Element<'static, ()> {
        BUILT.with(|b| b.set(b.get() + 1));
        iced::widget::text(words.repeat(*times)).into()
    }

    #[test]
    fn the_content_is_built_again_only_when_what_it_is_made_from_changes() {
        let built = || BUILT.with(Cell::get);
        let mut tree = Tree::new(&kept("la", 2, build));
        assert_eq!(built(), 1);
        // Another view of the same words.
        let same = String::from("la");
        tree.diff(&kept(same.as_str(), 2, build));
        assert_eq!(built(), 1);
        tree.diff(&kept("la", 3, build));
        assert_eq!(built(), 2);
        tree.diff(&kept("lu", 3, build));
        assert_eq!(built(), 3);
        tree.diff(&kept("lu", 3, build));
        assert_eq!(built(), 3);
    }
}
