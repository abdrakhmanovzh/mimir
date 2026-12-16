use std::path::PathBuf;

use gpui::{AppContext, Context, Entity, Focusable, Subscription, Window};
use mimir_platform::paths::home_dir;
use mimir_platform::{open_file, opened_files_dir};
use mimir_protocol::BlobSummary;

use super::super::inspector::ItemUpdate;
use super::super::text_input::TextInput;
use super::Launcher;
use crate::capture::parse_tags;
use crate::error::{DesktopError, DesktopResult};
use crate::files::{file_name, opened_path};
use crate::recall::{Toast, Tone};

impl Launcher {
    pub(super) fn watch_fields(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Subscription> {
        let [title, tag, note] = self.inspector.focus_targets(cx);
        vec![
            cx.on_blur(&title, window, |this, _, cx| this.commit_edits(cx)),
            cx.on_blur(&note, window, |this, _, cx| this.commit_edits(cx)),
            cx.on_blur(&tag, window, |this, _, cx| this.add_typed_tags(cx)),
        ]
    }

    pub(super) fn edit_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inspector.item_id().is_some() {
            self.panes.is_inspector_open = Some(true);
            focus_input(&self.inspector.title, window, cx);
            cx.notify();
        }
    }

    pub(super) fn confirm_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inspector.note.focus_handle(cx).is_focused(window) {
            self.inspector
                .note
                .update(cx, |note, cx| note.insert_newline(window, cx));
        } else if self.inspector.tag.focus_handle(cx).is_focused(window) {
            self.add_typed_tags(cx);
        } else {
            self.commit_edits(cx);
            window.focus(&self.focus, cx);
        }
    }

    pub(super) fn leave_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inspector.tag.focus_handle(cx).is_focused(window) {
            self.inspector
                .tag
                .update(cx, |tag, cx| tag.set_text("", cx));
        }
        window.focus(&self.focus, cx);
    }

    pub fn start_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        focus_input(&self.inspector.tag, window, cx);
        cx.notify();
    }

    fn add_typed_tags(&mut self, cx: &mut Context<Self>) {
        let tags = parse_tags(self.inspector.tag.read(cx).text());
        self.inspector
            .tag
            .update(cx, |tag, cx| tag.set_text("", cx));
        self.add_tags(&tags, cx);
    }

    pub fn add_tags(&mut self, tags: &[String], cx: &mut Context<Self>) {
        let update = self.inspector.add_tags(tags);
        self.save_item(update, cx);
    }

    pub fn remove_tag(&mut self, tag: &str, cx: &mut Context<Self>) {
        let update = self.inspector.remove_tag(tag);
        self.save_item(update, cx);
    }

    pub fn commit_edits(&mut self, cx: &mut Context<Self>) {
        let update = self.inspector.take_edits(cx);
        self.save_item(update, cx);
    }

    pub(super) fn is_saving(&self) -> bool {
        *self.unfinished_saves.borrow() > 0
    }

    pub fn saves_finished(&self) -> impl Future<Output = ()> + use<> {
        let mut unfinished = self.unfinished_saves.subscribe();
        async move {
            if unfinished.wait_for(|count| *count == 0).await.is_err() {
                tracing::debug!("launcher was gone before its edits were saved");
            }
        }
    }

    fn save_item(&self, update: Option<ItemUpdate>, cx: &mut Context<Self>) {
        let Some((item_id, request)) = update else {
            return;
        };
        self.unfinished_saves.send_modify(|count| *count += 1);
        cx.notify();
        let saved = self.recall.update_item(item_id.clone(), request);
        cx.spawn(async move |this, cx| {
            let outcome = saved.await;
            let finished = this.update(cx, |this, cx| this.finish_save(&item_id, outcome, cx));
            if finished.is_err() {
                tracing::debug!("launcher closed before the edit was confirmed");
            }
        })
        .detach();
    }

    fn finish_save(&mut self, item_id: &str, outcome: DesktopResult<()>, cx: &mut Context<Self>) {
        self.unfinished_saves.send_modify(|count| *count -= 1);
        if let Err(err) = outcome {
            self.inspector.keep_unsaved(item_id);
            let message = format!("Changes were not saved: {err}");
            self.show_toast(Toast::new(Tone::Error, message), cx);
        }
        if !self.is_saving() {
            self.apply(self.recall.state(), cx);
        }
    }

    pub fn open_blob(&self, blob: &BlobSummary, cx: &Context<Self>) {
        let blob = blob.clone();
        let recall = self.recall.clone();
        cx.spawn(async move |this, cx| {
            let opened = async {
                let staged = blob.clone();
                let path = cx
                    .background_spawn(async move {
                        opened_files_dir().map(|dir| opened_path(&dir, &staged))
                    })
                    .await?;
                recall
                    .save_blob(blob.item_id, blob.id, path.clone())
                    .await?;
                cx.background_spawn(async move { open_file(&path) }).await?;
                Ok::<_, DesktopError>(())
            };
            let opened = opened.await;
            let shown = this.update(cx, |this, cx| {
                if let Err(err) = opened {
                    this.show_toast(Toast::new(Tone::Error, err.to_string()), cx);
                }
            });
            if shown.is_err() {
                tracing::debug!("launcher closed before the file was opened");
            }
        })
        .detach();
    }

    pub fn save_blob(&self, blob: &BlobSummary, cx: &Context<Self>) {
        let folder = home_dir().unwrap_or_else(|| PathBuf::from("."));
        let chosen = cx.prompt_for_new_path(&folder, Some(&file_name(blob)));
        let (item_id, blob_id) = (blob.item_id.clone(), blob.id.clone());
        let recall = self.recall.clone();
        cx.spawn(async move |this, cx| {
            let toast = match chosen.await {
                Ok(Ok(Some(path))) => match recall.save_blob(item_id, blob_id, path).await {
                    Ok(()) => Toast::new(Tone::Success, "File saved"),
                    Err(err) => Toast::new(Tone::Error, err.to_string()),
                },
                Ok(Err(err)) => Toast::new(Tone::Error, err.to_string()),
                Ok(Ok(None)) | Err(_) => return,
            };
            if this
                .update(cx, |this, cx| this.show_toast(toast, cx))
                .is_err()
            {
                tracing::debug!("launcher closed before the file was saved");
            }
        })
        .detach();
    }
}

fn focus_input(input: &Entity<TextInput>, window: &mut Window, cx: &mut Context<Launcher>) {
    input.update(cx, |input, cx| input.select_all(window, cx));
    window.focus(&input.focus_handle(cx), cx);
}
