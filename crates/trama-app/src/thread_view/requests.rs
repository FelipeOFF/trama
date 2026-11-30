//! The forms of the transcript's request cards and the answers the person gives them.

use std::collections::HashMap;

use gpui::Entity;
use ui::prelude::*;

use super::ThreadView;
use crate::attention::RequestCard;
use crate::request_form::RequestForm;

/// The forms of the request cards that ask for fields, by the card's key.
#[derive(Default)]
pub(super) struct RequestForms(HashMap<u64, Entity<RequestForm>>);

impl RequestForms {
    /// The form of the card with the key, if it asks for fields.
    pub(super) fn get(&self, key: u64) -> Option<&Entity<RequestForm>> {
        self.0.get(&key)
    }

    /// Keeps the forms of the cards the transcript shows, and makes one for each new card that
    /// asks for fields; a form keeps what the person typed while its card stays.
    pub(super) fn sync(&mut self, cards: &[RequestCard], window: &mut Window, cx: &mut App) {
        self.0
            .retain(|key, _| cards.iter().any(|card| card.key == *key));
        for card in cards {
            if let Some(fields) = &card.form {
                self.0
                    .entry(card.key)
                    .or_insert_with(|| cx.new(|cx| RequestForm::new(fields, window, cx)));
            }
        }
    }
}

impl ThreadView {
    /// Answers the request of the card with the choice, and opens the page a question asks for.
    pub fn answer(&mut self, key: u64, choice: &str, cx: &mut Context<Self>) {
        let page = self
            .store
            .update(cx, |store, cx| store.answer(key, choice, None, cx));
        if let Some(page) = page {
            if let Some(receipt) = page.receipt {
                cx.spawn(async move |_, cx| {
                    if receipt.accepted().await {
                        cx.update(|cx| cx.open_url(&page.url));
                    }
                })
                .detach();
            } else {
                cx.open_url(&page.url);
            }
        }
    }

    pub(super) fn submit_request(&self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.request_forms.get(key) else {
            return;
        };
        if let Some(values) = form.update(cx, |form, cx| form.values(window, cx)) {
            self.store.update(cx, |store, cx| {
                store.answer(key, "submit", Some(values), cx);
            });
        }
    }
}
