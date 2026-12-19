use super::catalog::Source;
use super::store::{Package, Snapshot, Store, now};
use super::transfer::{self, Prepared};
use egui::Context;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

pub(super) enum Task {
    Project(Option<PathBuf>),
    Add(Source, String),
    Unsubscribe(i64),
    ChangeToken(i64, Source, String),
    Hours(u32),
    Refresh,
    Install(PathBuf, Box<Package>),
    Activate(PathBuf, String, String, u64),
    Rollback(PathBuf, String),
    Remove(PathBuf, String),
    SetDisabled(PathBuf, String, bool),
}

pub(super) enum Event {
    Snapshot(Option<PathBuf>, Snapshot),
    Error(String),
    Installed,
    Prepared(PathBuf, Box<Prepared>, u64),
}

pub(super) fn start(directory: PathBuf, ctx: Context) -> (SyncSender<Task>, Receiver<Event>) {
    let (submit, inbox) = mpsc::sync_channel(8);
    let (outbox, events) = mpsc::channel();
    std::thread::spawn(move || {
        let emit = |event| {
            let _ = outbox.send(event);
            ctx.request_repaint();
        };
        if let Err(error) = run(&directory, &inbox, &emit) {
            emit(Event::Error(error));
        }
    });
    (submit, events)
}

fn run(directory: &Path, inbox: &Receiver<Task>, emit: &impl Fn(Event)) -> Result<(), String> {
    let database = directory.join("catalog.sqlite3");
    let store = Store::open(&database)?;
    let client = transfer::client()?;
    let mut project = None;
    publish(&store, None, emit);
    let mut automatic = Instant::now();
    let mut manual = false;
    let mut refreshing = None;
    loop {
        if completed_refresh(&mut refreshing, emit) {
            publish(&store, project.as_deref(), emit);
        }
        let wait = if refreshing.is_some() {
            Duration::from_millis(200)
        } else {
            Duration::from_secs(2)
        };
        match inbox.recv_timeout(wait) {
            Ok(Task::Project(path)) => {
                project = path;
                publish(&store, project.as_deref(), emit);
            }
            Ok(Task::Refresh) => manual = true,
            Ok(task) => {
                match &task {
                    Task::Add(..) => automatic = Instant::now(),
                    Task::ChangeToken(..) => manual = true,
                    _ => {}
                }
                match apply(&store, directory, &client, task) {
                    Ok(Some(event)) => emit(event),
                    Ok(None) => {}
                    Err(error) => emit(Event::Error(error)),
                }
                publish(&store, project.as_deref(), emit);
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if refreshing.is_none() && (manual || Instant::now() >= automatic) {
            refreshing = Some(refresh_background(database.clone(), client.clone(), manual));
            automatic = Instant::now() + Duration::from_secs(60);
            manual = false;
        }
    }
    Ok(())
}

type Refresh = Receiver<Result<bool, String>>;

fn completed_refresh(flight: &mut Option<Refresh>, emit: &impl Fn(Event)) -> bool {
    let Some(receiver) = flight else { return false };
    let result = match receiver.try_recv() {
        Ok(result) => result,
        Err(mpsc::TryRecvError::Empty) => return false,
        Err(mpsc::TryRecvError::Disconnected) => Err(t!("marketplace.error.refresh").into_owned()),
    };
    *flight = None;
    match result {
        Ok(changed) => changed,
        Err(error) => {
            emit(Event::Error(error));
            false
        }
    }
}

fn refresh_background(
    database: PathBuf,
    client: reqwest::blocking::Client,
    force: bool,
) -> Refresh {
    let (outbox, inbox) = mpsc::channel();
    std::thread::spawn(move || {
        let result =
            Store::open(&database).and_then(|mut store| refresh(&mut store, &client, force));
        let _ = outbox.send(result);
    });
    inbox
}

fn publish(store: &Store, project: Option<&Path>, emit: &impl Fn(Event)) {
    match store.snapshot(project) {
        Ok(snapshot) => emit(Event::Snapshot(project.map(Path::to_owned), snapshot)),
        Err(error) => emit(Event::Error(error)),
    }
}

fn refresh(
    store: &mut Store,
    client: &reqwest::blocking::Client,
    force: bool,
) -> Result<bool, String> {
    let max_age = i64::from(store.hours()?) * 3600;
    let mut refreshed = false;
    for subscription in store.sources()? {
        if !force && !stale(subscription.checked, now(), max_age) {
            continue;
        }
        if let Err(error) = transfer::refresh(store, client, &subscription) {
            store.checked(subscription.id, Some(&error))?;
        }
        refreshed = true;
    }
    Ok(refreshed)
}

fn stale(checked: i64, now: i64, max_age: i64) -> bool {
    checked == 0 || now < checked || now.saturating_sub(checked) >= max_age
}

fn apply(
    store: &Store,
    directory: &Path,
    client: &reqwest::blocking::Client,
    task: Task,
) -> Result<Option<Event>, String> {
    match task {
        Task::Add(source, token) => {
            let id = store.subscribe(&source)?;
            if source.authenticated
                && !token.is_empty()
                && let Err(error) = transfer::set_token(&source, &token)
            {
                store.unsubscribe(id)?;
                return Err(error);
            }
        }
        Task::Unsubscribe(id) => {
            if let Some(record) = store.sources()?.into_iter().find(|source| source.id == id) {
                store.unsubscribe(id)?;
                transfer::remove_token(&record.source)?;
            }
        }
        Task::ChangeToken(id, source, token) => {
            if !store.sources()?.into_iter().any(|record| record.id == id) {
                return Err(t!("marketplace.error.expired").into_owned());
            }
            transfer::set_token(&source, &token)?;
            store.refresh_due(id)?;
        }
        Task::Hours(hours) => store.set_hours(hours.clamp(1, 168))?,
        Task::Install(project, package) => {
            install(store, directory, client, &project, &package)?;
            return Ok(Some(Event::Installed));
        }
        Task::Activate(project, plugin, hash, ticket) => {
            let record = store
                .installations(&project)?
                .into_iter()
                .find(|record| {
                    record.package.release.id == plugin
                        && record.package.release.sha256 == hash
                        && !record.disabled
                })
                .ok_or_else(|| t!("marketplace.error.not_installed").into_owned())?;
            let runtime = transfer::prepare(directory, &record.package)?;
            return Ok(Some(Event::Prepared(project, Box::new(runtime), ticket)));
        }
        Task::Rollback(project, plugin) => {
            let previous = store
                .installations(&project)?
                .into_iter()
                .find(|record| record.package.release.id == plugin)
                .and_then(|record| record.previous)
                .ok_or_else(|| t!("marketplace.error.rollback").into_owned())?;
            transfer::prepare(directory, &previous)?;
            store.rollback(&project, &plugin, &previous)?;
        }
        Task::Remove(project, plugin) => store.remove(&project, &plugin)?,
        Task::SetDisabled(project, plugin, disabled) => {
            store.set_disabled(&project, &plugin, disabled)?;
        }
        Task::Project(_) | Task::Refresh => {}
    }
    Ok(None)
}

pub(super) fn install(
    store: &Store,
    cache: &Path,
    client: &reqwest::blocking::Client,
    project: &Path,
    selection: &Package,
) -> Result<(), String> {
    // Refreshes can change the catalog while a button is being rendered.
    let package = store
        .snapshot(None)?
        .releases
        .into_iter()
        .find(|candidate| {
            candidate.subscription == selection.subscription
                && candidate.release.id == selection.release.id
                && candidate.release.version == selection.release.version
                && candidate.release.sha256 == selection.release.sha256
                && candidate.release.platform == selection.release.platform
                && candidate.release.arch == selection.release.arch
        })
        .ok_or_else(|| t!("marketplace.error.expired").into_owned())?;
    store.validate_upgrade(project, &package)?;
    transfer::cache_package(cache, client, &package)?;
    transfer::prepare(cache, &package)?;
    store.save_package(project, &package)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_is_due_on_first_launch_and_at_the_interval() {
        assert!(stale(0, 100, 21_600));
        assert!(stale(200, 100, 21_600));
        assert!(!stale(100, 21_699, 21_600));
        assert!(stale(100, 21_700, 21_600));
    }
}
