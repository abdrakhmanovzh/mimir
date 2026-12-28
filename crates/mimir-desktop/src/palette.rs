use std::fmt;
use std::future::{Future, pending};
use std::sync::Arc;

use mimir_platform::{Clipboard, open_url};
use mimir_plugin_rt::{ClientCommandAction, HookName, PluginCommand};
use mimir_protocol::ItemDetail;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::capture::CaptureSeed;
use crate::plugins::ClientPlugins;
use crate::recall::RecallCommand;
use crate::route::{Route, SettingsSection};
use crate::services::WindowCommand;
use mimir_cli::error::MimirResult;
use mimir_cli::presentation::headline;

const COMMAND_PREFIX: char = '>';

#[must_use]
pub fn command_input(search: &str) -> Option<&str> {
    search.strip_prefix(COMMAND_PREFIX)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteAction {
    Window(WindowCommand),
    Recall(RecallCommand),
    Navigate(Route),
    OpenGardener,
    CheckForUpdates,
    Plugin(ClientCommandAction),
}

#[derive(Debug, Clone, PartialEq)]
pub enum CommandEffect {
    Window(WindowCommand),
    Recall(RecallCommand),
    Navigate(Route),
    OpenGardener,
    CheckForUpdates,
    Search(String),
    Capture(CaptureSeed),
    Notify(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteEntry {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub shortcut: Option<&'static str>,
    pub plugin_id: Option<String>,
    pub action: PaletteAction,
}

impl PaletteEntry {
    fn builtin(id: &str, title: &str, action: PaletteAction) -> Self {
        Self {
            id: id.to_string(),
            title: title.to_string(),
            subtitle: None,
            shortcut: None,
            plugin_id: None,
            action,
        }
    }

    fn about(mut self, subtitle: &str) -> Self {
        self.subtitle = Some(subtitle.to_string());
        self
    }

    const fn on(mut self, shortcut: &'static str) -> Self {
        self.shortcut = Some(shortcut);
        self
    }

    fn matches(&self, needle: &str) -> bool {
        self.title.to_lowercase().contains(needle)
            || self
                .subtitle
                .as_ref()
                .is_some_and(|subtitle| subtitle.to_lowercase().contains(needle))
    }
}

impl From<PluginCommand> for PaletteEntry {
    fn from(PluginCommand { plugin_id, command }: PluginCommand) -> Self {
        Self {
            id: format!("{plugin_id}/{}", command.id),
            title: headline(&command.title),
            subtitle: command.subtitle.as_deref().map(headline),
            shortcut: None,
            plugin_id: Some(plugin_id),
            action: PaletteAction::Plugin(command.action),
        }
    }
}

#[must_use]
pub fn builtins() -> [PaletteEntry; 10] {
    let settings = |section| PaletteAction::Navigate(Route::Settings(section));
    [
        PaletteEntry::builtin(
            "capture-clipboard",
            "Capture the clipboard",
            PaletteAction::Window(WindowCommand::Capture),
        )
        .on("Ctrl+Shift+N"),
        PaletteEntry::builtin(
            "capture-screenshot",
            "Capture a region",
            PaletteAction::Window(WindowCommand::CaptureScreenshot),
        )
        .about("Screenshot")
        .on("Ctrl+Shift+S"),
        PaletteEntry::builtin(
            "ai-settings",
            "Auto-tagging",
            settings(SettingsSection::Classifier),
        )
        .about("AI classifier settings")
        .on("Ctrl+,"),
        PaletteEntry::builtin("profiles", "Profiles", settings(SettingsSection::Profiles))
            .about("Switch or edit")
            .on("Ctrl+Shift+P"),
        PaletteEntry::builtin("taxonomy-gardener", "Gardener", PaletteAction::OpenGardener)
            .about("Tidy up tags and collections")
            .on("Ctrl+Shift+G"),
        PaletteEntry::builtin("plugins", "Plugins", settings(SettingsSection::Plugins)),
        PaletteEntry::builtin("trash", "Trash", PaletteAction::Navigate(Route::Trash)),
        PaletteEntry::builtin(
            "refresh-vault",
            "Refresh",
            PaletteAction::Recall(RecallCommand::Refresh),
        )
        .about("Load the library again"),
        PaletteEntry::builtin(
            "check-updates",
            "Check for updates",
            PaletteAction::CheckForUpdates,
        ),
        PaletteEntry::builtin("quit", "Quit", PaletteAction::Window(WindowCommand::Quit))
            .on("Ctrl+Q"),
    ]
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaletteState {
    pub query: Option<String>,
    pub entries: Arc<Vec<PaletteEntry>>,
    pub selected: usize,
    pub is_loading: bool,
}

impl PaletteState {
    #[must_use]
    pub fn selected_entry(&self) -> Option<&PaletteEntry> {
        self.entries.get(self.selected)
    }

    fn position(&self, id: &str) -> Option<usize> {
        self.entries.iter().position(|entry| entry.id == id)
    }
}

type Reply = oneshot::Sender<MimirResult<CommandEffect>>;

#[derive(Debug)]
enum Message {
    Open {
        query: String,
        selected_item: Option<Arc<ItemDetail>>,
    },
    Close,
    SelectNext,
    SelectPrevious,
    Select(String),
    Run(Reply),
}

#[derive(Debug, Clone)]
pub struct PaletteHandle {
    messages: mpsc::UnboundedSender<Message>,
    state: watch::Receiver<PaletteState>,
}

impl PaletteHandle {
    pub fn open(&self, input: &str, selected_item: Option<Arc<ItemDetail>>) {
        self.post(Message::Open {
            query: input.trim().to_string(),
            selected_item,
        });
    }

    pub fn close(&self) {
        self.post(Message::Close);
    }

    pub fn select_next(&self) {
        self.post(Message::SelectNext);
    }

    pub fn select_previous(&self) {
        self.post(Message::SelectPrevious);
    }

    pub fn select(&self, id: String) {
        self.post(Message::Select(id));
    }

    pub fn run(&self) -> impl Future<Output = Option<MimirResult<CommandEffect>>> + Send + use<> {
        let (reply, outcome) = oneshot::channel();
        self.post(Message::Run(reply));
        async move { outcome.await.ok() }
    }

    #[must_use]
    pub fn state(&self) -> PaletteState {
        self.state.borrow().clone()
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<PaletteState> {
        self.state.clone()
    }

    fn post(&self, message: Message) {
        if self.messages.send(message).is_err() {
            tracing::debug!("command palette already stopped");
        }
    }
}

#[must_use]
pub fn palette(
    clipboard: Arc<dyn Clipboard>,
    plugins: ClientPlugins,
) -> (PaletteHandle, PaletteDriver) {
    let (messages, inbox) = mpsc::unbounded_channel();
    let (publisher, state) = watch::channel(PaletteState::default());
    (
        PaletteHandle { messages, state },
        PaletteDriver {
            messages: inbox,
            state: publisher,
            clipboard,
            plugins,
            plugin_entries: Vec::new(),
            evaluation: None,
            pending_run: None,
        },
    )
}

struct PendingRun {
    expected: Option<String>,
    reply: Reply,
}

pub struct PaletteDriver {
    messages: mpsc::UnboundedReceiver<Message>,
    state: watch::Sender<PaletteState>,
    clipboard: Arc<dyn Clipboard>,
    plugins: ClientPlugins,
    plugin_entries: Vec<PaletteEntry>,
    evaluation: Option<JoinHandle<Vec<PluginCommand>>>,
    pending_run: Option<PendingRun>,
}

impl fmt::Debug for PaletteDriver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaletteDriver")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl PaletteDriver {
    pub async fn run(mut self) {
        loop {
            tokio::select! {
                message = self.messages.recv() => match message {
                    Some(message) => self.handle(message),
                    None => return,
                },
                commands = evaluated(&mut self.evaluation) => self.finish_evaluation(commands),
            }
        }
    }

    fn handle(&mut self, message: Message) {
        match message {
            Message::Open {
                query,
                selected_item,
            } => self.open(query, selected_item),
            Message::Close => self.close(),
            Message::SelectNext => self.select(|state| Some(state.selected + 1)),
            Message::SelectPrevious => {
                self.select(|state| Some(state.selected.saturating_sub(1)));
            }
            Message::Select(id) => self.select(|state| state.position(&id)),
            Message::Run(reply) => self.run_selected(reply),
        }
    }

    fn open(&mut self, query: String, selected_item: Option<Arc<ItemDetail>>) {
        self.cancel_evaluation();
        let is_same_query = self.state.borrow().query.as_ref() == Some(&query);
        if !is_same_query {
            self.pending_run = None;
        }
        if self.plugins.provides(HookName::UiCommands) {
            let plugins = self.plugins.clone();
            let query = query.clone();
            self.evaluation = Some(tokio::spawn(async move {
                plugins.commands(query, selected_item).await
            }));
        }
        self.publish(query, is_same_query);
    }

    fn close(&mut self) {
        self.cancel_evaluation();
        self.pending_run = None;
        self.plugin_entries.clear();
        self.state.send_replace(PaletteState::default());
    }

    fn cancel_evaluation(&mut self) {
        if let Some(replaced) = self.evaluation.take() {
            replaced.abort();
        }
    }

    fn select(&self, target: impl FnOnce(&PaletteState) -> Option<usize>) {
        self.state.send_if_modified(|state| {
            let last = state.entries.len().saturating_sub(1);
            let selected = target(state).map_or(state.selected, |index| index.min(last));
            std::mem::replace(&mut state.selected, selected) != selected
        });
    }

    fn publish(&self, query: String, keeps_selection: bool) {
        let needle = query.to_lowercase();
        let entries: Vec<_> = builtins()
            .into_iter()
            .chain(self.plugin_entries.iter().cloned())
            .filter(|entry| entry.matches(&needle))
            .collect();
        self.state.send_modify(|state| {
            let kept = state
                .selected_entry()
                .filter(|_| keeps_selection)
                .and_then(|selected| entries.iter().position(|entry| entry.id == selected.id));
            state.selected = kept.unwrap_or_default();
            state.query = Some(query);
            state.entries = Arc::new(entries);
            state.is_loading = self.evaluation.is_some();
        });
    }

    fn finish_evaluation(&mut self, commands: Vec<PluginCommand>) {
        self.evaluation = None;
        self.plugin_entries = commands.into_iter().map(PaletteEntry::from).collect();
        let query = self.state.borrow().query.clone().unwrap_or_default();
        self.publish(query, true);

        if let Some(PendingRun { expected, reply }) = self.pending_run.take() {
            let entry = {
                let state = self.state.borrow();
                expected
                    .map_or(Some(0), |id| state.position(&id))
                    .and_then(|index| state.entries.get(index))
                    .cloned()
            };
            if let Some(entry) = entry {
                self.execute(entry.action, reply);
            }
        }
    }

    fn run_selected(&mut self, reply: Reply) {
        let selected = self.state.borrow().selected_entry().cloned();
        let is_settled = self.evaluation.is_none()
            || selected
                .as_ref()
                .is_some_and(|entry| entry.plugin_id.is_none());
        if !is_settled {
            self.pending_run = Some(PendingRun {
                expected: selected.map(|entry| entry.id),
                reply,
            });
        } else if let Some(entry) = selected {
            self.execute(entry.action, reply);
        }
    }

    fn execute(&self, action: PaletteAction, reply: Reply) {
        let clipboard = Arc::clone(&self.clipboard);
        tokio::spawn(async move {
            let outcome = perform(action, clipboard.as_ref()).await;
            if reply.send(outcome).is_err() {
                tracing::debug!("requester left before the command finished");
            }
        });
    }
}

async fn evaluated(evaluation: &mut Option<JoinHandle<Vec<PluginCommand>>>) -> Vec<PluginCommand> {
    let Some(evaluation) = evaluation else {
        return pending().await;
    };
    evaluation.await.unwrap_or_else(|err| {
        tracing::error!(error = %err, "failed to list plugin commands");
        Vec::new()
    })
}

async fn perform(action: PaletteAction, clipboard: &dyn Clipboard) -> MimirResult<CommandEffect> {
    Ok(match action {
        PaletteAction::Window(command) => CommandEffect::Window(command),
        PaletteAction::Recall(command) => CommandEffect::Recall(command),
        PaletteAction::Navigate(route) => CommandEffect::Navigate(route),
        PaletteAction::OpenGardener => CommandEffect::OpenGardener,
        PaletteAction::CheckForUpdates => CommandEffect::CheckForUpdates,
        PaletteAction::Plugin(action) => match action {
            ClientCommandAction::Copy { text } => {
                clipboard.write_text(&text).await?;
                CommandEffect::Notify("Copied text".to_string())
            }
            ClientCommandAction::OpenUrl { url } => {
                open_url(&url)?;
                CommandEffect::Notify("Opened in your browser".to_string())
            }
            ClientCommandAction::SetQuery { query } => CommandEffect::Search(query),
            ClientCommandAction::Capture { text, note, tags } => CommandEffect::Capture(
                CaptureSeed::new(text.unwrap_or_default(), note.unwrap_or_default(), &tags)?,
            ),
            ClientCommandAction::Notify { message } => CommandEffect::Notify(headline(&message)),
        },
    })
}
