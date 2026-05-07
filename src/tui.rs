use std::{
    cmp::Ordering,
    io,
    time::{Duration, Instant},
};

use aws_sdk_s3::Client;
use crossterm::{
    event::{self, Event, KeyCode, KeyEvent, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use nucleo_matcher::{
    pattern::{CaseMatching, Normalization, Pattern},
    Config, Matcher, Utf32Str,
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
    Frame, Terminal,
};
use tokio::{
    sync::mpsc::{self, UnboundedReceiver},
    task::JoinHandle,
};

use crate::{
    error::{AppError, AppResult},
    model::{BrowserEntry, DirectoryListing, S3Object},
    s3::{list_directory, list_objects_chunked},
};

const SEARCH_DEBOUNCE: Duration = Duration::from_millis(180);

type SearchLoadTask = JoinHandle<AppResult<usize>>;
type RankTask = JoinHandle<RankResult>;

#[derive(Debug)]
struct RankResult {
    query: String,
    object_count: usize,
    entries: Vec<BrowserEntry>,
    matches: Vec<MatchItem>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MatchItem {
    pub index: usize,
    pub score: u32,
}

#[derive(Debug)]
pub struct FinderState {
    listing: DirectoryListing,
    query: String,
    search_objects: Vec<S3Object>,
    search_complete: bool,
    rank_pending: bool,
    displayed_entries: Vec<BrowserEntry>,
    matches: Vec<MatchItem>,
    selected: usize,
}

impl FinderState {
    #[must_use]
    pub fn new(listing: DirectoryListing) -> Self {
        let displayed_entries = listing.entries.clone();
        let matches = rank_entries(&displayed_entries, "");
        Self {
            listing,
            query: String::new(),
            search_objects: Vec::new(),
            search_complete: false,
            rank_pending: false,
            displayed_entries,
            matches,
            selected: 0,
        }
    }

    #[must_use]
    pub fn query(&self) -> &str {
        &self.query
    }

    #[must_use]
    pub fn selected_entry(&self) -> Option<&BrowserEntry> {
        let match_item = self.matches.get(self.selected)?;
        self.displayed_entries.get(match_item.index)
    }

    #[must_use]
    pub fn selected_object(&self) -> Option<&S3Object> {
        match self.selected_entry()? {
            BrowserEntry::Directory { .. } => None,
            BrowserEntry::Object(object) => Some(object),
        }
    }

    pub fn push_char(&mut self, value: char) {
        let was_empty = self.query.is_empty();
        self.query.push(value);
        if was_empty {
            self.displayed_entries.clear();
            self.matches.clear();
            self.selected = 0;
        }
    }

    pub fn pop_char(&mut self) {
        self.query.pop();
        if self.query.is_empty() {
            self.refresh_directory_matches();
        }
    }

    pub fn clear_query(&mut self) {
        self.query.clear();
        self.refresh_directory_matches();
    }

    pub fn replace_listing(&mut self, listing: DirectoryListing) {
        self.listing = listing;
        self.query.clear();
        self.refresh_directory_matches();
    }

    #[must_use]
    pub fn has_search_objects(&self) -> bool {
        !self.search_objects.is_empty()
    }

    #[must_use]
    pub fn search_object_count(&self) -> usize {
        self.search_objects.len()
    }

    #[must_use]
    pub fn is_search_complete(&self) -> bool {
        self.search_complete
    }

    #[must_use]
    pub fn is_rank_pending(&self) -> bool {
        self.rank_pending
    }

    pub fn append_search_objects(&mut self, objects: Vec<S3Object>) {
        self.search_objects.extend(objects);
    }

    pub fn mark_search_complete(&mut self) {
        self.search_complete = true;
    }

    pub fn set_rank_pending(&mut self, value: bool) {
        self.rank_pending = value;
    }

    fn apply_rank_result(&mut self, result: RankResult) {
        if result.query != self.query || result.object_count > self.search_objects.len() {
            return;
        }

        self.displayed_entries = result.entries;
        self.matches = result.matches;
        self.selected = self.selected.min(self.matches.len().saturating_sub(1));
        self.rank_pending = false;
    }

    #[must_use]
    pub fn is_bucket_search(&self) -> bool {
        !self.query.is_empty()
    }

    #[must_use]
    pub fn parent_prefix(&self) -> Option<String> {
        parent_prefix(&self.listing.prefix)
    }

    pub fn select_next(&mut self) {
        if self.selected + 1 < self.matches.len() {
            self.selected += 1;
        }
    }

    pub fn select_previous(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    fn refresh_directory_matches(&mut self) {
        self.rank_pending = false;
        self.displayed_entries = self.listing.entries.clone();
        self.matches = rank_entries(&self.displayed_entries, "");
        self.selected = self.selected.min(self.matches.len().saturating_sub(1));
    }
}

#[must_use]
pub fn rank_objects(objects: &[S3Object], query: &str) -> Vec<MatchItem> {
    let entries = objects
        .iter()
        .cloned()
        .map(BrowserEntry::Object)
        .collect::<Vec<_>>();

    rank_entries(&entries, query)
}

#[must_use]
pub fn rank_entries(entries: &[BrowserEntry], query: &str) -> Vec<MatchItem> {
    if query.is_empty() {
        return entries
            .iter()
            .enumerate()
            .map(|(index, _)| MatchItem { index, score: 0 })
            .collect();
    }

    let mut matcher = Matcher::new(Config::DEFAULT);
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut utf32_buffer = Vec::new();
    let mut matches = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let label = entry.label();
            let haystack = Utf32Str::new(label, &mut utf32_buffer);
            match_score(label, query, haystack, &pattern, &mut matcher)
                .map(|score| MatchItem { index, score })
        })
        .collect::<Vec<_>>();

    matches.sort_by(|left, right| {
        right.score.cmp(&left.score).then_with(|| {
            entries[right.index]
                .is_directory()
                .cmp(&entries[left.index].is_directory())
                .then_with(|| {
                    entries[left.index]
                        .sort_label()
                        .cmp(entries[right.index].sort_label())
                })
        })
    });
    matches
}

fn match_score(
    key: &str,
    query: &str,
    haystack: Utf32Str<'_>,
    pattern: &Pattern,
    matcher: &mut Matcher,
) -> Option<u32> {
    let fuzzy_score = pattern.score(haystack, matcher);

    if contains_query(key, query) {
        return Some(1_000_000 + fuzzy_score.unwrap_or_default());
    }

    fuzzy_score
}

fn contains_query(key: &str, query: &str) -> bool {
    if key.contains(query) {
        return true;
    }

    key.to_lowercase().contains(&query.to_lowercase())
}

pub async fn run_browser(
    client: &Client,
    bucket: &str,
    initial_prefix: Option<&str>,
    max_keys: Option<usize>,
) -> AppResult<Option<S3Object>> {
    let mut terminal = TerminalSession::start()?;
    let listing = list_directory(client, bucket, initial_prefix, max_keys).await?;
    let mut state = FinderState::new(listing);
    let (search_chunks_tx, mut search_chunks_rx) = mpsc::unbounded_channel();
    let mut search_load_task = Some(spawn_search_load(
        client.clone(),
        bucket.to_owned(),
        max_keys,
        search_chunks_tx,
    ));
    let mut next_rank_at = None;
    let mut rank_task = None;

    loop {
        if drain_search_chunks(&mut search_chunks_rx, &mut state)
            && state.is_bucket_search()
            && next_rank_at.is_none()
            && rank_task.is_none()
        {
            next_rank_at = Some(Instant::now() + SEARCH_DEBOUNCE);
        }

        if search_load_task
            .as_ref()
            .is_some_and(tokio::task::JoinHandle::is_finished)
        {
            let task = search_load_task
                .take()
                .expect("search load task should exist after readiness check");
            task.await.map_err(|error| {
                AppError::S3(format!("bucket-wide search task failed: {error}"))
            })??;
            state.mark_search_complete();
            if state.is_bucket_search() {
                next_rank_at = Some(Instant::now());
            }
        }

        if rank_task
            .as_ref()
            .is_some_and(tokio::task::JoinHandle::is_finished)
        {
            let task = rank_task
                .take()
                .expect("rank task should exist after readiness check");
            let result = task
                .await
                .map_err(|error| AppError::S3(format!("search ranking task failed: {error}")))?;
            state.apply_rank_result(result);
        }

        if state.is_bucket_search()
            && rank_task.is_none()
            && next_rank_at.is_some_and(|instant| instant <= Instant::now())
        {
            next_rank_at = None;
            state.set_rank_pending(true);
            rank_task = Some(spawn_rank(
                state.query().to_owned(),
                state.search_objects.clone(),
            ));
        }

        terminal.draw(|frame| render(frame, &state))?;

        if !event::poll(Duration::from_millis(50))? {
            continue;
        }

        match event::read()? {
            Event::Key(key) if is_cancel(key) => return Ok(None),
            Event::Key(key) if is_confirm(key) => match state.selected_entry().cloned() {
                Some(BrowserEntry::Directory { prefix, .. }) => {
                    let listing = list_directory(client, bucket, Some(&prefix), max_keys).await?;
                    state.replace_listing(listing);
                }
                Some(BrowserEntry::Object(object)) => return Ok(Some(object)),
                None => {}
            },
            Event::Key(KeyEvent {
                code: KeyCode::Backspace,
                ..
            }) => {
                if state.query().is_empty() {
                    if let Some(prefix) = state.parent_prefix() {
                        let listing =
                            list_directory(client, bucket, Some(&prefix), max_keys).await?;
                        state.replace_listing(listing);
                    }
                } else {
                    state.pop_char();
                    if state.is_bucket_search() {
                        abort_rank_task(&mut rank_task);
                        next_rank_at = Some(Instant::now() + SEARCH_DEBOUNCE);
                    }
                }
            }
            Event::Key(KeyEvent {
                code: KeyCode::Left,
                ..
            }) => {
                if let Some(prefix) = state.parent_prefix() {
                    let listing = list_directory(client, bucket, Some(&prefix), max_keys).await?;
                    state.replace_listing(listing);
                }
            }
            Event::Key(KeyEvent {
                code: KeyCode::Right,
                ..
            }) => {
                if let Some(BrowserEntry::Directory { prefix, .. }) =
                    state.selected_entry().cloned()
                {
                    let listing = list_directory(client, bucket, Some(&prefix), max_keys).await?;
                    state.replace_listing(listing);
                }
            }
            Event::Key(KeyEvent {
                code: KeyCode::Down,
                ..
            })
            | Event::Key(KeyEvent {
                code: KeyCode::Char('n'),
                modifiers: KeyModifiers::CONTROL,
                ..
            }) => state.select_next(),
            Event::Key(KeyEvent {
                code: KeyCode::Up, ..
            })
            | Event::Key(KeyEvent {
                code: KeyCode::Char('p'),
                modifiers: KeyModifiers::CONTROL,
                ..
            }) => state.select_previous(),
            Event::Key(KeyEvent {
                code: KeyCode::Char(value),
                modifiers,
                ..
            }) if modifiers.is_empty() || modifiers == KeyModifiers::SHIFT => {
                state.push_char(value);
                abort_rank_task(&mut rank_task);
                next_rank_at = Some(Instant::now() + SEARCH_DEBOUNCE);
            }
            _ => {}
        }
    }
}

fn drain_search_chunks(
    search_chunks: &mut UnboundedReceiver<Vec<S3Object>>,
    state: &mut FinderState,
) -> bool {
    let mut changed = false;

    while let Ok(objects) = search_chunks.try_recv() {
        state.append_search_objects(objects);
        changed = true;
    }

    changed
}

fn abort_rank_task(rank_task: &mut Option<RankTask>) {
    if let Some(task) = rank_task.take() {
        task.abort();
    }
}

fn spawn_search_load(
    client: Client,
    bucket: String,
    max_keys: Option<usize>,
    chunks: mpsc::UnboundedSender<Vec<S3Object>>,
) -> SearchLoadTask {
    tokio::spawn(
        async move { list_objects_chunked(&client, &bucket, None, max_keys, chunks).await },
    )
}

fn spawn_rank(query: String, objects: Vec<S3Object>) -> RankTask {
    tokio::task::spawn_blocking(move || {
        let object_count = objects.len();
        let entries = objects
            .into_iter()
            .map(BrowserEntry::Object)
            .collect::<Vec<_>>();
        let matches = rank_entries(&entries, &query);

        RankResult {
            query,
            object_count,
            entries,
            matches,
        }
    })
}

fn render(frame: &mut Frame<'_>, state: &FinderState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(frame.area());

    let query =
        Paragraph::new(state.query()).block(Block::default().title("Query").borders(Borders::ALL));
    frame.render_widget(query, chunks[0]);

    let title = if state.is_bucket_search() {
        "bucket-wide search".to_owned()
    } else if state.listing.prefix.is_empty() {
        "s3://".to_owned()
    } else {
        format!("s3://{}", state.listing.prefix)
    };

    if state.is_bucket_search() && !state.has_search_objects() {
        let loading = Paragraph::new(
            "[loading] Loading first bucket page...\nYou can keep typing while results load.",
        )
        .block(Block::default().title(title).borders(Borders::ALL))
        .style(Style::default().fg(Color::Yellow));
        frame.render_widget(loading, chunks[1]);
        frame.render_widget(
            Paragraph::new("loading | Backspace edit query | Esc cancel"),
            chunks[2],
        );
        return;
    }

    let items = state
        .matches
        .iter()
        .filter_map(|match_item| state.displayed_entries.get(match_item.index))
        .map(|entry| match entry {
            BrowserEntry::Directory { name, .. } => ListItem::new(Line::from(vec![
                Span::styled("[D] ", Style::default().fg(Color::Yellow)),
                Span::styled(name, Style::default().fg(Color::Yellow)),
            ])),
            BrowserEntry::Object(object) => ListItem::new(Line::from(vec![
                Span::styled(
                    display_object_name(
                        &state.listing.prefix,
                        &object.key,
                        state.is_bucket_search(),
                    ),
                    Style::default().fg(Color::Cyan),
                ),
                Span::raw(format!("  {}", human_size(object.size))),
                Span::raw(
                    object
                        .last_modified
                        .as_deref()
                        .map(|value| format!("  {value}"))
                        .unwrap_or_default(),
                ),
            ])),
        })
        .collect::<Vec<_>>();

    let mut list_state = ListState::default();
    if !state.matches.is_empty() {
        list_state.select(Some(state.selected));
    }
    let list = List::new(items)
        .block(Block::default().title(title).borders(Borders::ALL))
        .highlight_style(
            Style::default()
                .bg(Color::Blue)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("> ");
    frame.render_stateful_widget(list, chunks[1], &mut list_state);

    let mut statuses = Vec::new();
    if state.is_bucket_search() && state.is_rank_pending() {
        statuses.push("[ranking]".to_owned());
    }
    if state.is_bucket_search() && !state.is_search_complete() {
        statuses.push(format!(
            "[loading] partial: {} objects indexed",
            state.search_object_count()
        ));
    }
    let load_status = if statuses.is_empty() {
        String::new()
    } else {
        format!(" | {}", statuses.join(" | "))
    };

    let footer = match state.matches.len().cmp(&1) {
        Ordering::Equal => {
            format!(
                "1 match{load_status} | Enter/Right open | Enter select | Backspace parent/query | Esc cancel"
            )
        }
        _ => format!(
            "{} matches{load_status} | Enter/Right open | Enter select | Backspace parent/query | Esc cancel",
            state.matches.len(),
        ),
    };
    frame.render_widget(Paragraph::new(footer), chunks[2]);
}

fn display_object_name<'a>(current_prefix: &str, key: &'a str, is_bucket_search: bool) -> &'a str {
    if is_bucket_search {
        key
    } else {
        key.strip_prefix(current_prefix).unwrap_or(key)
    }
}

fn human_size(size: i64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];

    let mut value = size.max(0) as f64;
    let mut unit_index = 0;

    while value >= 1024.0 && unit_index + 1 < UNITS.len() {
        value /= 1024.0;
        unit_index += 1;
    }

    if unit_index == 0 {
        format!("{} {}", value as u64, UNITS[unit_index])
    } else {
        format!("{value:.1} {}", UNITS[unit_index])
    }
}

fn parent_prefix(prefix: &str) -> Option<String> {
    if prefix.is_empty() {
        return None;
    }

    let trimmed = prefix.strip_suffix('/').unwrap_or(prefix);
    let Some((parent, _)) = trimmed.rsplit_once('/') else {
        return Some(String::new());
    };

    Some(format!("{parent}/"))
}

fn is_cancel(key: KeyEvent) -> bool {
    matches!(key.code, KeyCode::Esc)
        || matches!(
            key,
            KeyEvent {
                code: KeyCode::Char('c'),
                modifiers: KeyModifiers::CONTROL,
                ..
            }
        )
}

fn is_confirm(key: KeyEvent) -> bool {
    matches!(key.code, KeyCode::Enter)
}

struct TerminalSession {
    terminal: Terminal<CrosstermBackend<io::Stdout>>,
}

impl TerminalSession {
    fn start() -> AppResult<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen)?;
        let backend = CrosstermBackend::new(stdout);
        let terminal = Terminal::new(backend)?;

        Ok(Self { terminal })
    }

    fn draw<F>(&mut self, render: F) -> AppResult<()>
    where
        F: FnOnce(&mut Frame<'_>),
    {
        self.terminal.draw(render)?;
        Ok(())
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let _ = self.terminal.show_cursor();
    }
}

#[cfg(test)]
mod tests {
    use super::{human_size, parent_prefix, rank_entries, rank_objects, FinderState, RankResult};
    use crate::model::{BrowserEntry, DirectoryListing, S3Object};

    fn objects() -> Vec<S3Object> {
        vec![
            S3Object::new("logs/2026/app.log", 10, None),
            S3Object::new("reports/summary.csv", 20, None),
            S3Object::new("images/logo.png", 30, None),
        ]
    }

    #[test]
    fn empty_query_keeps_input_order() {
        let matches = rank_objects(&objects(), "");

        assert_eq!(
            matches.iter().map(|item| item.index).collect::<Vec<_>>(),
            [0, 1, 2]
        );
    }

    #[test]
    fn fuzzy_query_returns_matching_objects() {
        let matches = rank_objects(&objects(), "sum");

        assert_eq!(matches[0].index, 1);
    }

    #[test]
    fn unicode_substring_query_returns_matching_object() {
        let objects = vec![S3Object::new(
            "ตย.480.2567ธีปฏิบัติการให้สินเชื่อเพื่อช่วยเหลือผู้ประสบภัยพิบัติ.pdf",
            10,
            None,
        )];

        let matches = rank_objects(&objects, "ภัยพิบัติ");

        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].index, 0);
    }

    #[test]
    fn unicode_substring_query_matches_real_tree_line_format() {
        let objects = vec![S3Object::new(
            "│\u{a0}\u{a0} │\u{a0}\u{a0}     ├── ตย.480.2567ธีปฏิบัติการให้สินเชื่อเพื่อช่วยเหลือผู้ประสบภัยพิบัติ.pdf",
            10,
            None,
        )];

        let matches = rank_objects(&objects, "ภัยพิบัติ");

        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].index, 0);
    }

    #[test]
    fn finder_state_updates_query_and_selection() {
        let mut state = FinderState::new(DirectoryListing::new("", objects_as_entries()));
        state.append_search_objects(objects());

        state.push_char('l');
        state.push_char('o');
        apply_rank_for_current_query(&mut state);
        state.select_next();
        state.select_previous();

        assert_eq!(state.query(), "lo");
        assert_eq!(
            state.selected_object().map(|object| object.key.as_str()),
            Some("logs/2026/app.log")
        );
    }

    #[test]
    fn backspace_refreshes_matches() {
        let mut state = FinderState::new(DirectoryListing::new("", objects_as_entries()));
        state.append_search_objects(objects());

        state.push_char('z');
        apply_rank_for_current_query(&mut state);
        state.pop_char();

        assert_eq!(state.query(), "");
        assert_eq!(
            state.selected_object().map(|object| object.key.as_str()),
            Some("logs/2026/app.log")
        );
    }

    fn objects_as_entries() -> Vec<crate::model::BrowserEntry> {
        objects()
            .into_iter()
            .map(crate::model::BrowserEntry::Object)
            .collect()
    }

    #[test]
    fn non_empty_query_uses_bucket_wide_search_cache() {
        let mut state = FinderState::new(DirectoryListing::new(
            "",
            vec![BrowserEntry::directory("reports/", "reports/")],
        ));
        state.append_search_objects(objects());

        state.push_char('s');
        state.push_char('u');
        state.push_char('m');
        apply_rank_for_current_query(&mut state);

        assert!(state.is_bucket_search());
        assert_eq!(
            state.selected_object().map(|object| object.key.as_str()),
            Some("reports/summary.csv")
        );
    }

    #[test]
    fn resolves_parent_prefixes() {
        assert_eq!(parent_prefix("top/child/"), Some("top/".to_owned()));
        assert_eq!(parent_prefix("top/"), Some(String::new()));
        assert_eq!(parent_prefix(""), None);
    }

    #[test]
    fn formats_human_readable_sizes() {
        assert_eq!(human_size(999), "999 B");
        assert_eq!(human_size(1024), "1.0 KiB");
        assert_eq!(human_size(1_572_864), "1.5 MiB");
    }

    fn apply_rank_for_current_query(state: &mut FinderState) {
        let query = state.query().to_owned();
        let entries = state
            .search_objects
            .iter()
            .cloned()
            .map(BrowserEntry::Object)
            .collect::<Vec<_>>();
        let matches = rank_entries(&entries, &query);

        state.apply_rank_result(RankResult {
            query,
            object_count: entries.len(),
            entries,
            matches,
        });
    }
}
